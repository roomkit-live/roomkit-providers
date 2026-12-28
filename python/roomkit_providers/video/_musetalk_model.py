"""MuseTalk v1.5 inference state for one portrait."""

from __future__ import annotations

import importlib
import io
import logging
import sys
import threading
from pathlib import Path
from typing import Any

import numpy as np

logger = logging.getLogger(__name__)
_IMPORT_LOCK = threading.Lock()


def _import_musetalk(directory: Path) -> None:
    """Make a local checkout importable without permanently changing sys.path."""
    with _IMPORT_LOCK:
        package = directory / "musetalk"
        if not (package / "utils" / "utils.py").is_file():
            raise ImportError(f"MuseTalk source not found at {directory}")
        path = str(directory)
        added = path not in sys.path
        if added:
            sys.path.append(path)
        try:
            for name in ("utils", "audio_processor", "face_parsing", "blending"):
                module = importlib.import_module(f"musetalk.utils.{name}")
                if not Path(module.__file__).resolve().is_relative_to(package):
                    raise ImportError("A different MuseTalk checkout is already loaded")
        finally:
            if added:
                sys.path.remove(path)


def _face_parser(directory: Path) -> Any:
    """Use the backbone embedded in the trained face parser checkpoint."""
    import torch
    from musetalk.utils.face_parsing import FaceParsing

    checkpoint = directory / "models" / "face-parse-bisent" / "79999_iter.pth"

    class LocalFaceParsing(FaceParsing):
        def model_init(self) -> Any:
            # MuseTalk first initializes a ResNet from a legacy tar archive
            # that torch cannot read in weights-only mode. The final state
            # already contains every ResNet tensor. Supply it in memory to
            # the same initializer without changing torch.load or the cwd.
            state = torch.load(checkpoint, map_location="cpu", weights_only=True)
            prefix = "cp.resnet."
            backbone = {k.removeprefix(prefix): v for k, v in state.items() if k.startswith(prefix)}
            if not backbone:
                raise ValueError("MuseTalk face parser checkpoint has no ResNet weights")
            data = io.BytesIO()
            torch.save(backbone, data)
            data.seek(0)
            return super().model_init(resnet_path=data, model_pth=str(checkpoint))

    return LocalFaceParsing()


class Model:
    """Keep the loaded networks and precomputed blend for exactly one session."""

    def __init__(self, provider: Any, reference_image: bytes, width: int, height: int) -> None:
        self._musetalk_dir = provider._musetalk_dir
        self._device = provider._device
        self._batch_size = provider._batch_size
        self._whisper_dir = provider._whisper_dir
        self._bbox_shift = provider._bbox_shift
        self._fps = provider.fps
        self._width = width
        self._height = height
        _import_musetalk(self._musetalk_dir)
        self._load_models()
        self._preprocess_face(reference_image)

    def _load_models(self) -> None:
        """Load MuseTalk v1.5 models (VAE, UNet, PE, Whisper)."""
        import torch
        from musetalk.utils.audio_processor import AudioProcessor
        from musetalk.utils.utils import load_all_model
        from transformers import WhisperModel

        models = self._musetalk_dir / "models"
        self._vae, self._unet, self._pe = load_all_model(
            device=self._device,
            unet_model_path=str(models / "musetalkV15" / "unet.pth"),
            unet_config=str(models / "musetalkV15" / "musetalk.json"),
            vae_type=str(models / "sd-vae"),
        )

        self._timesteps = torch.tensor([0], device=self._device)

        self._pe = self._pe.half().to(self._device)
        self._vae.vae = self._vae.vae.half().to(self._device)
        self._unet.model = self._unet.model.half().to(self._device)
        self._weight_dtype = self._unet.model.dtype

        whisper_path = str(self._musetalk_dir / self._whisper_dir)
        self._audio_processor = AudioProcessor(
            feature_extractor_path=whisper_path,
        )
        # Typed as Any: transformers' stubs wrap from_pretrained so ty can
        # not call .to() on its result, and only where torch is installed.
        whisper: Any = WhisperModel.from_pretrained(whisper_path)  # nosec B615
        self._whisper = whisper.to(
            device=self._device,
            dtype=self._weight_dtype,
        ).eval()
        self._whisper.requires_grad_(False)
        logger.info("MuseTalk v1.5 models loaded on %s", self._device)

    def _preprocess_face(self, reference_image: bytes) -> None:
        """Preprocess face: detect bbox, VAE-encode, build blending mask."""
        import cv2
        from PIL import Image

        img = Image.open(io.BytesIO(reference_image)).convert("RGB")
        img.thumbnail((self._width, self._height), Image.Resampling.LANCZOS)
        canvas = Image.new("RGB", (self._width, self._height), (0, 0, 0))
        offset_x = (self._width - img.width) // 2
        offset_y = (self._height - img.height) // 2
        canvas.paste(img, (offset_x, offset_y))
        self._ref_image = np.array(canvas)

        bbox = self._detect_face_bbox(self._ref_image)
        self._coord = bbox

        # VAE-encode the face region (256x256 BGR)
        x1, y1, x2, y2 = bbox
        crop_rgb = self._ref_image[y1:y2, x1:x2]
        crop_bgr = cv2.cvtColor(crop_rgb, cv2.COLOR_RGB2BGR)
        crop_bgr = cv2.resize(crop_bgr, (256, 256))
        self._ref_latent = self._vae.get_latents_for_unet(crop_bgr)

        from musetalk.utils.blending import get_image_prepare_material

        self._mask, self._mask_crop_box = get_image_prepare_material(
            self._ref_image, bbox, fp=_face_parser(self._musetalk_dir)
        )

        # Pre-compute blending constants (avoids per-frame PIL overhead)
        self._ref_bgr = self._ref_image[:, :, ::-1].copy()
        self._crop_box = tuple(self._mask_crop_box)
        self._mask_float_3ch = (self._mask.astype(np.float32) / 255.0)[..., np.newaxis]

        # Cache the float32 body crop (same every frame)
        x_s, y_s, x_e, y_e = self._crop_box
        img_h, img_w = self._ref_bgr.shape[:2]
        ry_s, ry_e = max(0, y_s), min(img_h, y_e)
        rx_s, rx_e = max(0, x_s), min(img_w, x_e)
        self._body_crop_float = self._ref_bgr[ry_s:ry_e, rx_s:rx_e].astype(np.float32)

        logger.info("Reference face preprocessed: bbox=%s", bbox)

    def _detect_face_bbox(self, image: Any) -> tuple[int, int, int, int]:
        """Detect face bbox with expansion for MuseTalk quality."""
        import cv2

        h, w = image.shape[:2]
        # OpenCV 5 no longer includes Haar detection or the cascade files.
        classifier = getattr(cv2, "CascadeClassifier", None)
        directory = getattr(getattr(cv2, "data", None), "haarcascades", None)
        faces = ()
        if classifier is not None and directory:
            cascade = classifier(str(Path(directory) / "haarcascade_frontalface_default.xml"))
            if not cascade.empty():
                faces = cascade.detectMultiScale(
                    cv2.cvtColor(image, cv2.COLOR_RGB2GRAY),
                    scaleFactor=1.1,
                    minNeighbors=5,
                    minSize=(50, 50),
                )
        if len(faces) == 0:
            margin = min(h, w) // 8
            logger.warning("Face detection unavailable or no face found, using center crop")
            return (margin, margin, w - margin, h - margin)

        fx, fy, fw, fh = faces[0]
        cx, cy = fx + fw // 2, fy + fh // 2

        # Expand: 1.5x horizontal, 1.8x vertical (more chin/neck)
        exp_w = int(fw * 1.5) // 2
        exp_h_up = int(fh * 0.8)
        exp_h_down = int(fh * 1.0)

        x1 = max(0, cx - exp_w)
        y1 = max(0, cy - exp_h_up + self._bbox_shift)
        x2 = min(w, cx + exp_w)
        y2 = min(h, cy + exp_h_down)

        logger.info("Face detected: expanded=(%d,%d,%d,%d)", x1, y1, x2, y2)
        return (x1, y1, x2, y2)

    def _extract_features(
        self,
        audio_np: Any,
        sample_rate: int,
    ) -> tuple[list[Any], int]:
        """Extract whisper mel features directly from numpy audio.

        Bypasses librosa.load + temp file — feeds numpy straight to
        the whisper feature extractor.
        """
        segment_length = 30 * sample_rate
        segments = [
            audio_np[i : i + segment_length] for i in range(0, len(audio_np), segment_length)
        ]
        features = []
        for seg in segments:
            feat = self._audio_processor.feature_extractor(
                seg,
                return_tensors="pt",
                sampling_rate=sample_rate,
            ).input_features.to(dtype=self._weight_dtype)
            features.append(feat)
        return features, len(audio_np)

    def infer(
        self,
        audio_np: Any,
        num_frames: int,
        sample_rate: int,
    ) -> list[Any]:
        """Run MuseTalk inference from numpy audio."""
        import torch
        from musetalk.utils.utils import datagen

        features, audio_len = self._extract_features(audio_np, sample_rate)
        if not features:
            return []

        whisper_chunks = self._audio_processor.get_whisper_chunk(
            features,
            self._device,
            self._weight_dtype,
            self._whisper,
            audio_len,
            fps=self._fps,
        )

        whisper_chunks = whisper_chunks[:num_frames]
        latent_list = [self._ref_latent] * len(whisper_chunks)
        gen = datagen(whisper_chunks, latent_list, self._batch_size)

        results: list[Any] = []
        with torch.no_grad():
            for whisper_batch, latent_batch in gen:
                audio_feat = self._pe(whisper_batch.to(self._device))
                latent_batch = latent_batch.to(
                    device=self._device,
                    dtype=self._unet.model.dtype,
                )
                pred = self._unet.model(
                    latent_batch,
                    self._timesteps,
                    encoder_hidden_states=audio_feat,
                ).sample
                pred = pred.to(
                    device=self._device,
                    dtype=self._vae.vae.dtype,
                )
                recon = self._vae.decode_latents(pred)
                for frame in recon:
                    results.append(self._blend_fast(frame))
                    if len(results) >= num_frames:
                        return results
        return results

    def _blend_fast(self, face_bgr: Any) -> Any:
        """Fast numpy blending — replaces per-frame PIL conversion.

        Avoids: PIL.fromarray x2, PIL.crop, PIL.paste, PIL→numpy
        per frame. Uses pre-computed float32 mask and body crop instead.
        """
        import cv2

        x1, y1, x2, y2 = self._coord
        x_s, y_s, x_e, y_e = self._crop_box
        img_h, img_w = self._ref_bgr.shape[:2]

        face_resized = cv2.resize(
            face_bgr.astype(np.uint8),
            (x2 - x1, y2 - y1),
        )

        # Clamp crop region to image bounds
        ry_s, ry_e = max(0, y_s), min(img_h, y_e)
        rx_s, rx_e = max(0, x_s), min(img_w, x_e)
        my_s, mx_s = ry_s - y_s, rx_s - x_s
        my_e = my_s + (ry_e - ry_s)
        mx_e = mx_s + (rx_e - rx_s)

        # Build face_large: crop with generated face pasted in
        result = self._ref_bgr.copy()
        face_large = result[ry_s:ry_e, rx_s:rx_e].copy()

        fy, fx = y1 - ry_s, x1 - rx_s
        fh = min(face_resized.shape[0], ry_e - y1)
        fw = min(face_resized.shape[1], rx_e - x1)
        if fy >= 0 and fx >= 0 and fh > 0 and fw > 0:
            face_large[fy : fy + fh, fx : fx + fw] = face_resized[:fh, :fw]

        # Alpha blend with pre-computed mask (no PIL overhead)
        mask = self._mask_float_3ch[my_s:my_e, mx_s:mx_e]
        blended = face_large.astype(np.float32) * mask + self._body_crop_float * (1.0 - mask)
        result[ry_s:ry_e, rx_s:rx_e] = blended.astype(np.uint8)

        # BGR → RGB for VideoFrame
        return result[:, :, ::-1]
