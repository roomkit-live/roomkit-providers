"""Tests for the ai|coustics denoiser provider."""

from __future__ import annotations

import sys
from unittest.mock import patch

import pytest
from fake_aic_sdk import fake_sdk
from pipeline_helpers import load_private_copy
from roomkit.voice import AudioFrame

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def _make_provider(sdk, config=None):
    """Reload module and construct AICousticsDenoiserProvider on a fake aic_sdk."""
    fakes = {"aic_sdk": sdk}
    with patch.dict(sys.modules, fakes):
        aic_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)
        if config is not None:
            return aic_mod.AICousticsDenoiserProvider(config), aic_mod
        return aic_mod.AICousticsDenoiserProvider(), aic_mod


def _make_frame(n_bytes: int = 320) -> AudioFrame:
    return AudioFrame(
        data=b"\x01\x00" * (n_bytes // 2),
        sample_rate=16000,
        channels=1,
        sample_width=2,
    )


# ---------------------------------------------------------------------------
# Tests
# ---------------------------------------------------------------------------


class TestAICousticsDenoiserConfig:
    def test_defaults(self):
        sdk = fake_sdk()
        fakes = {"aic_sdk": sdk}
        with patch.dict(sys.modules, fakes):
            aic_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)
            config = aic_mod.AICousticsDenoiserConfig()

        assert config.model == "quail-vf-2.3-l-16khz"
        assert config.enhancement_level == 0.8
        assert config.num_channels == 1

    def test_license_from_env(self):
        sdk = fake_sdk()
        fakes = {"aic_sdk": sdk}
        with (
            patch.dict(sys.modules, fakes),
            patch.dict("os.environ", {"AIC_SDK_LICENSE": "test-key"}),
        ):
            aic_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)
            config = aic_mod.AICousticsDenoiserConfig()

        assert config._resolved_license_key == "test-key"


class TestAICousticsDenoiserProviderConstructor:
    def test_defaults(self):
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)

        assert provider.name == "aicoustics"
        assert provider._streams == {}  # enhancers are per stream, lazy

    def test_import_error(self):
        """Missing aic_sdk raises ImportError."""
        fakes = {"aic_sdk": None}
        with patch.dict(sys.modules, fakes):
            aic_mod = load_private_copy("roomkit_providers.pipeline.denoiser.aicoustics", fakes)
            with pytest.raises((ImportError, ModuleNotFoundError)):
                aic_mod.AICousticsDenoiserProvider()


class TestAICousticsDenoiserProviderProcess:
    def test_process_lazy_init(self):
        """First process() call triggers lazy initialization."""
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)
        assert provider._streams == {}

        frame = _make_frame(n_bytes=320)
        result = provider.process(frame, "s1")

        assert provider._streams["s1"].enhancers
        assert isinstance(result, AudioFrame)

    def test_process_short_frame_uses_fixed_delay(self):
        """Frame smaller than a chunk returns silence of the same duration."""
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)

        # Force initialization
        provider._ensure_enhancers(provider._state_for("s1"))

        small_frame = _make_frame(n_bytes=100)
        result = provider.process(small_frame, "s1")
        assert result is not small_frame
        assert result.data == b"\x00" * 100


class TestAICousticsDenoiserProviderStreams:
    def test_each_stream_gets_its_own_enhancer(self):
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)

        provider.process(_make_frame(n_bytes=320), "alice")
        provider.process(_make_frame(n_bytes=320), "bob")

        assert set(provider._streams) == {"alice", "bob"}
        assert len(sdk.enhancers) == 2

    def test_repeat_frames_reuse_one_enhancer_per_stream(self):
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)

        for _ in range(3):
            provider.process(_make_frame(n_bytes=320), "alice")

        assert len(sdk.enhancers) == 1

    def test_buffers_do_not_bleed_between_streams(self):
        """A partial frame on one stream must not complete another's chunk."""
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)

        half = _make_frame(n_bytes=160)
        provider.process(half, "alice")
        result = provider.process(half, "bob")

        # Bob has only half a chunk of his own — passthrough, not Alice's tail.
        assert result is not half
        assert result.data == b"\x00" * len(half.data)
        assert len(provider._streams["alice"].buffer) == 160
        assert len(provider._streams["bob"].buffer) == 160


class TestAICousticsDenoiserProviderReset:
    def test_reset_drops_only_that_stream(self):
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)

        provider._state_for("alice").buffer = b"\x00" * 100
        provider._state_for("bob").buffer = b"\x00" * 50

        provider.reset("alice")

        assert "alice" not in provider._streams
        assert provider._streams["bob"].buffer == b"\x00" * 50


class TestAICousticsDenoiserProviderClose:
    def test_close_releases_every_stream(self):
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)

        provider._ensure_enhancers(provider._state_for("alice"))
        provider._ensure_enhancers(provider._state_for("bob"))

        provider.close()
        assert provider._streams == {}

    def test_process_after_close_does_not_recreate_enhancer(self):
        sdk = fake_sdk()
        provider, _ = _make_provider(sdk)
        provider.close()
        frame = _make_frame()

        assert provider.process(frame, "s1") is frame
        assert sdk.enhancers == []
