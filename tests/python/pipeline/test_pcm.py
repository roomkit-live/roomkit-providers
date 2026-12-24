"""Shared PCM level measurements are independent of the SDK's private utilities."""

from roomkit_providers.pipeline._pcm import pcm16_energy


def test_energy_uses_complete_signed_samples_and_a_wide_accumulator() -> None:
    assert pcm16_energy(b"") == 0
    assert pcm16_energy(b"\x00\x80" * 320 + b"\xff\x7f\x01") == 320 * 32768**2 + 32767**2
