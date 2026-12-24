"""Level measurement shared by local audio stages."""


def pcm16_energy(data: bytes) -> int:
    """Sum the squares of complete little-endian samples without PCM16 overflow."""
    import numpy as np

    samples = np.frombuffer(data, dtype="<i2", count=len(data) // 2).astype(np.int64)
    return int(samples @ samples)
