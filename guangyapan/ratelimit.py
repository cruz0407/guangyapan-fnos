"""Shared token-bucket rate limiters for transfers.

A single bucket is shared by every download (or upload) worker, so the
configured limit applies to the *sum* of all concurrent transfers rather
than to each task individually.
"""

import threading
import time
from typing import Callable, Optional

MIN_BURST_BYTES = 16 * 1024
MAX_RATE_BPS = 1024 * 1024 * 1024  # 1 GB/s hard ceiling


class TokenBucket:
    """Thread-safe byte-per-second token bucket.

    ``rate_bps <= 0`` means unlimited: every ``consume`` returns at once.
    """

    def __init__(self, rate_bps: int = 0, burst_seconds: float = 0.25):
        self._cv = threading.Condition(threading.Lock())
        self._burst_seconds = max(0.05, float(burst_seconds))
        self._rate = 0
        self._capacity = 0
        self._tokens = 0.0
        self._last = time.monotonic()
        self.set_rate_bps(rate_bps)

    # ------------------------------------------------------------------ state
    @property
    def rate_bps(self) -> int:
        with self._cv:
            return self._rate

    @property
    def rate_kbps(self) -> float:
        return self.rate_bps / 1024.0

    @property
    def active(self) -> bool:
        return self.rate_bps > 0

    def _capacity_for(self, rate: int) -> int:
        if rate <= 0:
            return 0
        return max(MIN_BURST_BYTES, int(rate * self._burst_seconds))

    def _refill_locked(self) -> None:
        now = time.monotonic()
        elapsed = max(0.0, now - self._last)
        self._last = now
        if self._rate <= 0:
            self._tokens = 0.0
            return
        self._tokens = min(float(self._capacity), self._tokens + elapsed * self._rate)

    # ------------------------------------------------------------------ config
    def set_rate_bps(self, rate_bps: int) -> None:
        try:
            rate = int(rate_bps or 0)
        except (TypeError, ValueError):
            rate = 0
        rate = max(0, min(MAX_RATE_BPS, rate))
        with self._cv:
            self._refill_locked()
            self._rate = rate
            self._capacity = self._capacity_for(rate)
            if rate <= 0:
                self._tokens = 0.0
            else:
                self._tokens = min(self._tokens, float(self._capacity))
            self._cv.notify_all()

    def set_rate_kbps(self, rate_kbps: float) -> None:
        self.set_rate_bps(int(float(rate_kbps or 0) * 1024))

    # ----------------------------------------------------------------- consume
    def consume(self, nbytes: int, is_cancelled: Optional[Callable[[], bool]] = None,
                poll_interval: float = 0.2) -> bool:
        """Block until ``nbytes`` may be transferred.

        Returns ``False`` if ``is_cancelled`` becomes true while waiting.
        """
        try:
            n = int(nbytes)
        except (TypeError, ValueError):
            return True
        if n <= 0:
            return True

        with self._cv:
            while True:
                if is_cancelled is not None and is_cancelled():
                    return False
                if self._rate <= 0:
                    return True
                self._refill_locked()
                if self._tokens >= n:
                    self._tokens -= n
                    return True
                if n > self._capacity:
                    # A single chunk bigger than the whole bucket: wait for a
                    # full bucket, then pay the difference as short-lived debt.
                    if self._tokens >= self._capacity:
                        self._tokens -= n
                        return True
                    wait = max((self._capacity - self._tokens) / self._rate, 0.01)
                else:
                    wait = max((n - self._tokens) / self._rate, 0.01)
                self._cv.wait(min(wait, poll_interval))
