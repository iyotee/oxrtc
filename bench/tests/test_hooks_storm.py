"""The hostile receivers behave as named and the storm's judges fail what they should (F23 HKD3)."""

from __future__ import annotations

import asyncio
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from hooks import hostile_sink, storm  # noqa: E402

REQUEST = b"POST /hook HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\n{}"


async def ask(mode: str, take: int = 4096, limit: float = 2.0) -> tuple[bytes, dict]:
    """What a receiver in `mode` answers to one request, within `limit` seconds, and its counts."""
    sink = hostile_sink.Sink(mode)
    port = await sink.start()
    got = b""
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    try:
        writer.write(REQUEST)
        end = asyncio.get_running_loop().time() + limit
        while len(got) < take and (left := end - asyncio.get_running_loop().time()) > 0:
            chunk = await asyncio.wait_for(reader.read(take - len(got)), left)
            if not chunk:
                break
            got += chunk
    except (TimeoutError, asyncio.TimeoutError, ConnectionError):
        pass
    finally:
        writer.close()
        await sink.stop()
    return got, sink.counts()


class Sinks(unittest.IsolatedAsyncioTestCase):
    async def test_each_mode_answers_as_its_name_says(self) -> None:
        got, counts = await ask("ok", limit=0.5)
        self.assertEqual((got, counts["requests"]), (hostile_sink.OK, 1))
        for mode in ("hang", "slow_accept"):
            self.assertEqual((await ask(mode, limit=0.3))[0], b"", mode)
        trickled = (await ask("trickle", limit=1.2))[0]
        self.assertTrue(0 < len(trickled) < 6, trickled)
        for mode in ("huge_head", "huge_body"):
            self.assertEqual(len((await ask(mode, take=200_000, limit=5.0))[0]), 200_000, mode)
        self.assertGreater((await ask("many_headers", take=20_000))[0].count(b"\r\nX-"), 1000)
        self.assertEqual((await ask("reset", limit=1.0))[0], b"")
        self.assertIn(b"301 Moved\r\nLocation: http://127.0.0.1:", (await ask("loop301", limit=0.5))[0])
        self.assertEqual((await ask("junk"))[0], hostile_sink.JUNK)
        self.assertIn(b"Retry-After: 1", (await ask("busy", limit=0.5))[0])
        self.assertIn(b"POST /hook HTTP/1.1", (await ask("echo", limit=0.5))[0])

    async def test_an_unknown_mode_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            hostile_sink.Sink("kind")

    async def test_a_request_over_the_bound_is_not_read(self) -> None:
        reader = asyncio.StreamReader()
        reader.feed_data(f"POST / HTTP/1.1\r\nContent-Length: {hostile_sink.MAX_REQUEST + 1}\r\n\r\n".encode())
        self.assertIsNone(await hostile_sink.read_request(reader))


def samples(rss_end: float) -> list[dict]:
    return [{"t": float(t), "rss_mb": 20.0 if t < 40 else rss_end, "handles": 100, "threads": 7}
            for t in range(0, 60, 5)]


def one(**changes) -> dict:
    endpoint = {"events": 100, "delivered": 0, "retried": 0, "failed": 40, "queued": 0, "in_flight": 0,
                "drops": {"rate": 60}}
    return endpoint | changes


class Judges(unittest.TestCase):
    def failed(self, checks: list[dict]) -> list[str]:
        return [c["name"] for c in checks if not c["ok"]]

    def test_growth_after_the_warm_up_fails_and_a_flat_run_passes(self) -> None:
        self.assertEqual(self.failed(storm.flat_checks(samples(20.0), 60)), [])
        self.assertEqual(self.failed(storm.flat_checks(samples(45.0), 60)), ["flat rss_mb"])
        self.assertEqual(len(self.failed(storm.flat_checks([], 60))), 3)

    def test_a_queue_past_its_bound_fails(self) -> None:
        report = {"endpoints": {"a": {"queued": storm.QUEUE + 1, "in_flight": 0}}}
        self.assertEqual(self.failed(storm.queue_checks([report])), ["queues bounded"])

    def test_a_starved_healthy_receiver_and_an_uncounted_event_fail(self) -> None:
        final = {"endpoints": {"ok": one(delivered=2400, failed=0, drops={}, events=2400), "hang": one()}}
        self.assertEqual(self.failed(storm.outcome_checks(final, 48)), [])
        final["endpoints"] = {"ok": one(delivered=10, failed=0, drops={}, events=2400), "hang": one(failed=1)}
        self.assertEqual(len(self.failed(storm.outcome_checks(final, 48))), 2)

    def test_two_warnings_a_minute_per_endpoint_pass_and_a_third_fails(self) -> None:
        line = "2026 WARN oxrtc_hooks::worker: an event was dropped endpoint=hang count=1\n"
        self.assertEqual(self.failed(storm.warning_checks(line * 2, ["hang"], 30)), [])
        self.assertEqual(self.failed(storm.warning_checks(line * 3, ["hang"], 30)), ["warnings are limited"])

    def test_a_planted_secret_anywhere_fails(self) -> None:
        self.assertEqual(self.failed(storm.secret_checks({"log": "nothing"})), [])
        for secret in storm.SECRETS.values():
            bare = secret.removeprefix("Bearer ")
            self.assertEqual(self.failed(storm.secret_checks({"log": f"x {bare}"})), ["no planted secret comes out"])
        self.assertIn(storm.SECRETS["path"], storm.url_for("ok", 1))
        self.assertTrue(storm.url_for("junk", 1).startswith("https://"))


if __name__ == "__main__":
    unittest.main()
