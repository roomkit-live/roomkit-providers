"""Configuration shared by the PostgreSQL providers."""


def owned_pool(pool: object, module: str, provider: str) -> None:
    if pool is not None:
        raise TypeError(
            f"{provider} owns its native pool. Pass a DSN or use PG* settings. "
            f"To reuse an asyncpg pool, use roomkit.{module}.{provider}."
        )


def check_sizes(min_size: int, max_size: int) -> None:
    if min_size < 0:
        raise ValueError("min_size is expected to be greater than or equal to zero")
    if max_size <= 0:
        raise ValueError("max_size is expected to be greater than zero")
