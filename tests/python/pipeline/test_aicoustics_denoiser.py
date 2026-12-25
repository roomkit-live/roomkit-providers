"""Tests for AICousticsDenoiserProvider."""

from __future__ import annotations

import struct
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

import numpy as np
import pytest
from fake_aic_sdk import EnhancerParameter, fake_sdk
from pipeline_helpers import load_private_copy
from roomkit.voice import AudioFrame

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

# The fake SDK's block: 160 samples (10 ms at 16 kHz).
_FRAME_SIZE = 160


def _frame(
    n_samples: int = _FRAME_SIZE,
    value: int = 0,
    sample_rate: int = 16000,
    timestamp_ms: float | None = None,
) -> AudioFrame:
    """Create a PCM-16 mono AudioFrame with *n_samples* samples."""
    data = struct.pack(f"<{n_samples}h", *([value] * n_samples))
    return AudioFrame(
        data=data,
        sample_rate=sample_rate,
        channels=1,
        sample_width=2,
        timestamp_ms=timestamp_ms,
    )


def _make_provider(
    aic: SimpleNamespace | None = None,
    **config_kwargs: Any,
) -> Any:
    """Create an AICousticsDenoiserProvider on a fake aic_sdk."""
    fakes = {"aic_sdk": aic or fake_sdk()}
    with patch.dict("sys.modules", fakes):
        dn_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)

        cfg = dn_mod.AICousticsDenoiserConfig(**config_kwargs)
        return dn_mod.AICousticsDenoiserProvider(cfg)


# ---------------------------------------------------------------------------
# Process — basic denoising
# ---------------------------------------------------------------------------


class TestProcess:
    def test_process_returns_new_frame(self) -> None:
        provider = _make_provider()

        frame_in = _frame(_FRAME_SIZE, value=100)
        frame_out = provider.process(frame_in, "s1")

        assert isinstance(frame_out, AudioFrame)
        assert frame_out is not frame_in
        assert len(frame_out.data) == len(frame_in.data)
        assert frame_out.sample_rate == frame_in.sample_rate
        assert frame_out.channels == frame_in.channels
        assert frame_out.sample_width == frame_in.sample_width

    def test_process_converts_denoised_samples(self) -> None:
        provider = _make_provider(fake_sdk(lambda samples: np.full_like(samples, 0.5)))

        frame_in = _frame(_FRAME_SIZE, value=1000)
        frame_out = provider.process(frame_in, "s1")

        out_samples = struct.unpack(f"<{_FRAME_SIZE}h", frame_out.data)
        expected = int(0.5 * 32767)
        for s in out_samples:
            assert s == expected

    def test_process_preserves_timestamp(self) -> None:
        provider = _make_provider()

        frame_in = _frame(_FRAME_SIZE, timestamp_ms=42.5)
        frame_out = provider.process(frame_in, "s1")

        assert frame_out.timestamp_ms == 42.5

    def test_process_copies_metadata(self) -> None:
        provider = _make_provider()

        frame_in = _frame(_FRAME_SIZE)
        frame_in.metadata["source"] = "test"
        frame_out = provider.process(frame_in, "s1")

        assert frame_out.metadata["source"] == "test"
        # Mutation of output must not affect input.
        frame_out.metadata["extra"] = True
        assert "extra" not in frame_in.metadata

    def test_process_error_returns_original(self) -> None:
        def fail(_: np.ndarray[Any, Any]) -> np.ndarray[Any, Any]:
            raise RuntimeError("boom")

        provider = _make_provider(fake_sdk(fail))

        frame = _frame(_FRAME_SIZE, value=500)
        result = provider.process(frame, "s1")

        # Should return the original frame on error.
        assert result is frame

    def test_failed_start_is_tried_once_per_stream(self) -> None:
        aic = fake_sdk()
        attempts: list[object] = []

        def refuse(*args: object) -> None:
            attempts.append(args)
            raise RuntimeError("invalid license")

        aic.Enhancer = refuse
        provider = _make_provider(aic)
        frame = _frame(_FRAME_SIZE, value=500)

        assert provider.process(frame, "s1") is frame
        assert provider.process(frame, "s1") is frame
        assert len(attempts) == 1

        provider.reset("s1")
        provider.process(frame, "s1")
        assert len(attempts) == 2


# ---------------------------------------------------------------------------
# Frame buffering
# ---------------------------------------------------------------------------


class TestFrameBuffering:
    def test_partial_frame_uses_fixed_delay_instead_of_reemitting_raw_audio(self) -> None:
        """A buffered fragment is represented by delay, not raw duplicate audio."""
        provider = _make_provider()

        half = _FRAME_SIZE // 2
        frame = _frame(half, value=100)
        result = provider.process(frame, "s1")

        assert result is not frame
        assert len(result.data) == len(frame.data)
        assert result.data == b"\x00" * len(frame.data)

    def test_exact_chunk_processed(self) -> None:
        """Frames exactly matching the SDK chunk size are processed."""
        aic = fake_sdk()
        provider = _make_provider(aic)

        frame = _frame(_FRAME_SIZE, value=100)
        provider.process(frame, "s1")

        assert len(aic.enhancers[0].blocks) == 1

    def test_two_halves_produce_output(self) -> None:
        """Two half-frames should eventually trigger processing."""
        aic = fake_sdk()
        provider = _make_provider(aic)

        half = _FRAME_SIZE // 2
        frame1 = _frame(half, value=100)
        frame2 = _frame(half, value=200)

        provider.process(frame1, "s1")
        assert len(aic.enhancers[0].blocks) == 0

        provider.process(frame2, "s1")
        assert len(aic.enhancers[0].blocks) == 1

    def test_irregular_chunks_preserve_sample_order_with_one_chunk_delay(self) -> None:
        provider = _make_provider(fake_sdk(lambda samples: samples))
        half = _FRAME_SIZE // 2

        first = provider.process(_frame(half, value=100), "s1")
        second = provider.process(_frame(half, value=200), "s1")
        third = provider.process(_frame(_FRAME_SIZE, value=300), "s1")

        assert first.data + second.data == b"\x00" * (_FRAME_SIZE * 2)
        delayed = struct.unpack(f"<{_FRAME_SIZE}h", third.data)
        assert all(abs(sample - 100) <= 1 for sample in delayed[:half])
        assert all(abs(sample - 200) <= 1 for sample in delayed[half:])

    def test_stereo_pcm_is_deinterleaved_and_reinterleaved_correctly(self) -> None:
        aic = fake_sdk(lambda samples: samples)
        left = np.linspace(-0.5, 0.5, _FRAME_SIZE, dtype=np.float32)
        right = np.linspace(0.5, -0.5, _FRAME_SIZE, dtype=np.float32)
        provider = _make_provider(aic, num_channels=2)
        interleaved = np.stack([left, right], axis=1).reshape(-1)
        pcm = bytes(np.clip(interleaved * 32767, -32767, 32767).astype(np.int16).tobytes())
        frame = AudioFrame(pcm, 16000, 2, 2)

        result = provider.process(frame, "stereo")

        # The way back to PCM16 rounds by one step at most.
        steps = np.frombuffer(result.data, np.int16) - np.frombuffer(frame.data, np.int16)
        assert np.abs(steps).max() <= 1
        assert result.metadata["noise_suppressed"]
        # Each channel has its own enhancer: one keeps the state of one voice.
        for enhancer, channel in zip(aic.enhancers, (left, right), strict=True):
            assert np.allclose(enhancer.blocks[0], channel, atol=1 / 16384)

    def test_double_chunk_processed_twice(self) -> None:
        """A frame with 2x the chunk size triggers two process() calls."""
        aic = fake_sdk()
        provider = _make_provider(aic)

        frame = _frame(_FRAME_SIZE * 2, value=100)
        provider.process(frame, "s1")

        assert len(aic.enhancers[0].blocks) == 2


# ---------------------------------------------------------------------------
# Config
# ---------------------------------------------------------------------------


class TestConfig:
    def test_default_model(self) -> None:
        fakes = {"aic_sdk": fake_sdk()}
        with patch.dict("sys.modules", fakes):
            dn_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)

            assert dn_mod.AICousticsDenoiserConfig().model == "quail-vf-2.3-l-16khz"

    @pytest.mark.parametrize(
        ("kwargs", "match"),
        [
            ({"enhancement_level": 1.1}, "enhancement_level"),
            ({"num_channels": 3}, "num_channels"),
            ({"sample_rate": 0}, "sample_rate"),
        ],
    )
    def test_invalid_config_fails_fast(self, kwargs: dict[str, Any], match: str) -> None:
        with patch.dict("sys.modules", {"aic_sdk": fake_sdk()}):
            from roomkit_providers.pipeline.denoiser.aicoustics import AICousticsDenoiserConfig

            with pytest.raises(ValueError, match=match):
                AICousticsDenoiserConfig(**kwargs)

    def test_config_flows_to_sdk(self) -> None:
        aic = fake_sdk()
        provider = _make_provider(
            aic,
            model="quail-ms-l-8khz",
            model_dir="/tmp/custom",
            license_key="test-key-123",
            enhancement_level=0.6,
            sample_rate=8000,
        )

        # Trigger lazy init.
        provider.process(_frame(80, sample_rate=8000), "s1")

        assert aic.downloads == [("quail-ms-l-8khz", "/tmp/custom")]
        (enhancer,) = aic.enhancers
        assert enhancer.license_key == "test-key-123"
        assert (enhancer.config.sample_rate, enhancer.config.block_size) == (8000, 80)
        assert enhancer.context.parameters == {EnhancerParameter.EnhancementLevel: 0.6}


# ---------------------------------------------------------------------------
# Lazy initialization
# ---------------------------------------------------------------------------


class TestLazyInit:
    def test_enhancer_not_created_until_first_process(self) -> None:
        provider = _make_provider()

        assert provider._streams == {}

        provider.process(_frame(_FRAME_SIZE), "s1")
        assert len(provider._streams["s1"].enhancers) == 1

    def test_enhancer_only_created_once(self) -> None:
        aic = fake_sdk()
        provider = _make_provider(aic)

        provider.process(_frame(_FRAME_SIZE), "s1")
        provider.process(_frame(_FRAME_SIZE), "s1")

        assert len(aic.enhancers) == 1

    def test_streams_share_the_model_and_not_the_enhancer(self) -> None:
        aic = fake_sdk()
        provider = _make_provider(aic)

        provider.process(_frame(_FRAME_SIZE), "alice")
        provider.process(_frame(_FRAME_SIZE), "bob")

        assert len(aic.enhancers) == 2
        assert len(aic.downloads) == 1
        assert set(provider._streams) == {"alice", "bob"}


# ---------------------------------------------------------------------------
# Name property
# ---------------------------------------------------------------------------


class TestName:
    def test_name(self) -> None:
        provider = _make_provider()
        assert provider.name == "aicoustics"


# ---------------------------------------------------------------------------
# Lifecycle — reset / close
# ---------------------------------------------------------------------------


class TestLifecycle:
    def test_reset_clears_buffer(self) -> None:
        provider = _make_provider()

        # Buffer a partial frame.
        half = _FRAME_SIZE // 2
        provider.process(_frame(half, value=100), "s1")
        assert len(provider._streams["s1"].buffer) > 0

        provider.reset("s1")
        assert "s1" not in provider._streams

    def test_reset_recreates_enhancer(self) -> None:
        aic = fake_sdk()
        provider = _make_provider(aic)

        # Initialize.
        provider.process(_frame(_FRAME_SIZE), "s1")
        assert len(provider._streams["s1"].enhancers) == 1

        provider.reset("s1")
        # The next frame builds a fresh enhancer, clearing the model's
        # recurrent state.
        provider.process(_frame(_FRAME_SIZE), "s1")
        assert len(aic.enhancers) == 2

    def test_reset_leaves_other_streams_alone(self) -> None:
        provider = _make_provider()

        half = _FRAME_SIZE // 2
        provider.process(_frame(half, value=100), "alice")
        provider.process(_frame(half, value=100), "bob")

        provider.reset("alice")

        assert "alice" not in provider._streams
        assert len(provider._streams["bob"].buffer) > 0

    def test_close_releases_every_stream(self) -> None:
        provider = _make_provider()

        provider.process(_frame(_FRAME_SIZE), "alice")
        provider.process(_frame(_FRAME_SIZE), "bob")

        provider.close()
        assert provider._streams == {}

    def test_double_close(self) -> None:
        provider = _make_provider()

        provider.close()
        provider.close()  # Must not raise.

    def test_reset_before_init_is_safe(self) -> None:
        provider = _make_provider()
        provider.reset("s1")  # Must not raise.

    def test_process_after_close_does_not_recreate_enhancer(self) -> None:
        aic = fake_sdk()
        provider = _make_provider(aic)
        provider.close()
        frame = _frame()

        assert provider.process(frame, "s1") is frame
        assert aic.enhancers == []
        assert provider._streams == {}


class TestFormatValidation:
    def test_wrong_sample_rate_is_bypassed_without_enhancer(self) -> None:
        aic = fake_sdk()
        provider = _make_provider(aic)
        frame = _frame(sample_rate=24000)

        assert provider.process(frame, "s1") is frame
        assert aic.enhancers == []
        assert provider._streams == {}


# ---------------------------------------------------------------------------
# Import error
# ---------------------------------------------------------------------------


class TestImportError:
    def test_import_error_when_aic_sdk_not_installed(self) -> None:
        fakes = {"aic_sdk": None}
        with patch.dict("sys.modules", fakes):
            dn_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)

            with pytest.raises(ImportError, match="aic-sdk is required"):
                dn_mod.AICousticsDenoiserProvider(dn_mod.AICousticsDenoiserConfig())


# ---------------------------------------------------------------------------
# Environment variable license key
# ---------------------------------------------------------------------------


class TestEnvLicenseKey:
    def test_defaults_to_env_var(self) -> None:
        fakes = {"aic_sdk": fake_sdk()}
        with patch.dict("sys.modules", fakes):
            dn_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)

            with patch.dict("os.environ", {"AIC_SDK_LICENSE": "env-key-456"}):
                cfg = dn_mod.AICousticsDenoiserConfig()
                assert cfg._resolved_license_key == "env-key-456"

    def test_explicit_key_overrides_env(self) -> None:
        fakes = {"aic_sdk": fake_sdk()}
        with patch.dict("sys.modules", fakes):
            dn_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)

            with patch.dict("os.environ", {"AIC_SDK_LICENSE": "env-key"}):
                cfg = dn_mod.AICousticsDenoiserConfig(license_key="explicit-key")
                assert cfg._resolved_license_key == "explicit-key"

    def test_empty_when_no_key(self) -> None:
        fakes = {"aic_sdk": fake_sdk()}
        with patch.dict("sys.modules", fakes):
            dn_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)

            with patch.dict("os.environ", {}, clear=True):
                cfg = dn_mod.AICousticsDenoiserConfig()
                assert cfg._resolved_license_key == ""
