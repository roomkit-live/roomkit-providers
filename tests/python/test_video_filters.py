"""Exercise optional stages without downloading models or opening a camera."""

from __future__ import annotations

import importlib.util
import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

from roomkit.video import VideoFrame
from roomkit.video.pipeline import FilterContext
from roomkit.video.pipeline.overlay import MockOverlayRenderer, Overlay, OverlayFilter
from roomkit_providers.video import (
    CensorVideoFilter,
    FaceTouchConfig,
    FaceTouchFilter,
    FaceZone,
    TextOverlayRenderer,
    VideoEffectTransform,
    WatermarkFilter,
    YOLODetectorFilter,
    subtitle_overlay,
)


def camera(sequence=1):
    return VideoFrame(
        data=bytes([255, 0, 0]) * 128 * 96,
        width=128,
        height=96,
        codec="raw_rgb24",
        metadata={"camera": "left"},
        sequence=sequence,
    )


def result(*corners):
    boxes = Mock()
    boxes.__len__ = Mock(return_value=len(corners))
    boxes.cls = [0] * len(corners)
    boxes.conf = [0.9] * len(corners)
    boxes.xyxy = [Mock(tolist=Mock(return_value=box)) for box in corners]
    return [SimpleNamespace(boxes=boxes, names=["person"])]


class ObjectTests(unittest.TestCase):
    def test_boxes_preserve_rgb_and_metadata(self):
        detector = YOLODetectorFilter(draw_boxes=True)
        detector._model = Mock(return_value=result([-1.2, 1.5, 180, 50]))
        ctx = FilterContext()
        frame = camera()
        rendered = detector.filter(frame, ctx)
        self.assertEqual(detector._model.call_args.args[0][0, 0].tolist(), [0, 0, 255])
        self.assertEqual(rendered.data[:3], frame.data[:3])
        self.assertNotEqual(rendered.data, frame.data)
        self.assertEqual(rendered.metadata, frame.metadata)
        self.assertEqual(ctx.events[0].data.metadata["box"], [0, 1, 128, 50])

    def test_appearance_cache_and_return_are_scoped_to_one_session(self):
        hit = result([4, 2, 12, 5])
        detector = YOLODetectorFilter(every_n_frames=2)
        detector._model = Mock(side_effect=[hit, hit, result(), hit])
        for sequence, session, present, appeared in [
            (1, "left", True, True),
            (1, "right", True, True),
            (2, "left", True, False),
            (3, "left", False, False),
            (4, "left", False, False),
            (5, "left", True, True),
        ]:
            ctx = FilterContext(session_id=session)
            detector.filter(camera(sequence), ctx)
            self.assertEqual("person" in ctx.labels_detected, present)
            self.assertEqual(
                [e.data.frame_sequence for e in ctx.events], [sequence] if appeared else []
            )

    def test_invalid_box_still_blocks_live_and_cached_frames(self):
        detector = YOLODetectorFilter(every_n_frames=2)
        detector._model = Mock(return_value=result([9, 0, 1, 2]))
        censor = CensorVideoFilter({"person"})
        for sequence in [1, 2]:
            ctx = FilterContext()
            frame = detector.filter(camera(sequence), ctx)
            hidden = censor.filter(frame, ctx)
            self.assertEqual(hidden.metadata, frame.metadata)
            self.assertEqual(hidden.data, bytes(len(frame.data)))
            self.assertEqual(ctx.events, [])


class FaceTests(unittest.TestCase):
    def test_each_camera_gets_its_first_frame(self):
        detector = FaceTouchFilter(FaceTouchConfig(every_n_frames=2))
        with patch.object(detector, "_detect") as detect:
            for session in ["a", "b", "a", "b"]:
                detector.filter(camera(), FilterContext(session_id=session))
            self.assertEqual(
                [call.args[1].session_id for call in detect.call_args_list], ["a", "b"]
            )

    def test_hand_model_failure_releases_the_open_face_model(self):
        detector = FaceTouchFilter()
        mp = Mock()
        face = mp.tasks.vision.FaceLandmarker.create_from_options.return_value
        mp.tasks.vision.HandLandmarker.create_from_options.side_effect = RuntimeError("hand model")
        module = "roomkit_providers.video._mediapipe_face_touch"
        with (
            patch(module + "._load_mediapipe", return_value=mp),
            patch(module + "._resolve_model", return_value="unused"),
            self.assertRaisesRegex(RuntimeError, "hand model"),
        ):
            detector.filter(camera(), FilterContext())
        detector.close()
        face.close.assert_called_once()

    def test_no_hands_in_one_camera_does_not_reset_another(self):
        detector = FaceTouchFilter(FaceTouchConfig(every_n_frames=1))
        detector._face_detector = Mock()
        detector._hand_detector = Mock()
        detector._mp = Mock()
        detector._face_detector.detect.return_value.face_landmarks = []
        detector.filter(camera(), FilterContext(session_id="a"))
        zone = SimpleNamespace(consecutive_frames=2, cooldown_remaining=3)
        detector._sessions["a"].zones[FaceZone.CHIN] = zone
        detector.filter(camera(), FilterContext(session_id="b"))
        self.assertEqual((zone.consecutive_frames, zone.cooldown_remaining), (2, 3))
        detector.filter(camera(), FilterContext(session_id="a"))
        self.assertEqual((zone.consecutive_frames, zone.cooldown_remaining), (0, 2))


class RenderTests(unittest.TestCase):
    def test_custom_subtitles_need_no_opencv(self):
        kit = Mock()
        layer = OverlayFilter([MockOverlayRenderer()])
        self.assertIs(subtitle_overlay(kit, overlay_filter=layer), layer)
        kit.hook.assert_called_once()

    @unittest.skipUnless(importlib.util.find_spec("cv2"), "OpenCV extra")
    def test_red_text_is_red_in_the_output_pixels(self):
        layer = OverlayFilter([TextOverlayRenderer()])
        layer.add_overlay(
            Overlay(id="label", content="TEST", style={"color": (255, 0, 0), "bg_color": None})
        )
        frame = camera()
        black = CensorVideoFilter({"person"}).filter(
            frame, FilterContext(labels_detected={"person"})
        )
        pixels = layer.filter(black, FilterContext()).data
        self.assertEqual([max(pixels[i::3]) for i in range(3)], [255, 0, 0])

    @unittest.skipUnless(importlib.util.find_spec("cv2"), "OpenCV extra")
    def test_effect_and_watermark_preserve_source(self):
        result = VideoEffectTransform("invert").transform(camera())
        self.assertEqual(result.data[:3], bytes([0, 255, 255]))
        stamped = WatermarkFilter(text="TEST").filter(result, FilterContext())
        self.assertNotEqual(stamped.data, result.data)
        self.assertEqual(stamped.metadata["camera"], "left")
