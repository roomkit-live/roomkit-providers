"""Regression tests for delayed recognition, playback feedback and session teardown."""

from __future__ import annotations

import asyncio
import unittest
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

from roomkit import RealtimeVoiceChannel, RoomKit
from roomkit.providers.ai.mock import MockAIProvider
from roomkit.voice import AudioChunk, AudioFrame
from roomkit.voice.pipeline.vad import EnergyVADProvider
from roomkit.voice.realtime.mock import MockRealtimeTransport
from roomkit_providers.realtime._duplex_alignment import heard_prefix
from roomkit_providers.realtime.duplex import DuplexAIEngine, DuplexProvider, Reply, Utterance

WORDS = [{"word": "dix", "end": 0.02}, {"word": "onze", "end": 0.08}]


def utterance(reply=None):
    turn = Utterance(bytearray(640), final=True, during=reply)
    turn.ready.set()
    return turn


class Synthesizer:
    async def synthesize_stream(self, text, *, voice=None):
        yield AudioChunk(data=bytes(4 * 960), sample_rate=24000)


class BufferedTransport(MockRealtimeTransport):
    """Hold back 60 of 80 ms even after receipt of the end of response."""

    def __init__(self):
        super().__init__()
        self.playing = False
        self.observers = []
        self.sent_all = asyncio.Event()
        self.interrupted = asyncio.Event()

    @property
    def supports_playback_callback(self):
        return True

    def on_audio_played(self, callback):
        self.observers.append(callback)
        return lambda: self.observers.remove(callback)

    def confirm(self, session, ms, *, ended=False):
        for callback in self.observers:
            callback(
                session,
                AudioFrame(
                    data=bytes(ms * 48),
                    sample_rate=24000,
                    metadata={"played_bytes": ms * 48, "playback_ended": ended},
                ),
            )

    async def send_audio(self, session, audio):
        await super().send_audio(session, audio)
        if not self.playing:
            self.playing = True
            self.confirm(session, 20)

    def end_of_response(self, session):
        self.sent_all.set()

    def is_playing(self, session):
        return self.playing

    def interrupt(self, session):
        if self.playing:
            self.interrupted.set()
            self.playing = False


class PlaybackTests(unittest.IsolatedAsyncioTestCase):
    def test_decimal_boundaries_do_not_skip_or_anticipate_a_word(self):
        for end, expected in [(4.03, "10, 11"), (4.0301, "10")]:
            words = [WORDS[0], {"word": "onze", "end": end}]
            self.assertEqual(heard_prefix("10, 11.", words, 4029), "10")
            self.assertEqual(heard_prefix("10, 11.", words, 4030), expected)
            self.assertEqual(heard_prefix("10, 11.", words, 4031), "10, 11")

    async def run_buffered(self, *, observe, stop, early_end=False):
        model = MockAIProvider(responses=["Dix, onze.", "Suite."])
        sink = BufferedTransport()
        stt = AsyncMock()
        stt.transcribe.return_value = SimpleNamespace(text="Compte.")
        aligner = AsyncMock()
        aligner.transcribe.return_value = SimpleNamespace(words=WORDS)
        provider = DuplexProvider(
            DuplexAIEngine(model),
            stt,
            Synthesizer(),
            Mock(),
            aligner=aligner,
            transport=sink if observe else None,
        )
        shown = []
        provider.on_transcription(
            lambda s, text, role, final: (
                shown.append(text) if role == "assistant" and final else None
            )
        )
        async with asyncio.timeout(4), RoomKit() as kit:
            channel = RealtimeVoiceChannel(
                "voice",
                provider=provider,
                transport=sink,
                input_sample_rate=16000,
                output_sample_rate=24000,
            )
            kit.register_channel(channel)
            await kit.create_room(room_id="room")
            await kit.attach_channel("room", "voice")
            session = await channel.start_session("room", "user", connection=None)
            try:
                provider.queue.put_nowait(utterance())
                await provider.queue.join()
                reply = provider.active
                release = asyncio.Event()

                async def recognize(audio):
                    await release.wait()
                    return SimpleNamespace(text="Stop !")

                stt.transcribe.side_effect = recognize
                if not observe:
                    # The caller starts while PCM is still being sent.
                    provider.queue.put_nowait(utterance(reply))
                await sink.sent_all.wait()
                self.assertIs(provider.active, reply)
                self.assertEqual(shown, [])
                if stop:
                    if observe:
                        # The caller starts during the buffered tail.
                        provider.queue.put_nowait(utterance(reply))
                    release.set()
                    await provider.queue.join()
                    self.assertTrue(sink.interrupted.is_set())
                    self.assertEqual(reply.position, 20)
                    self.assertEqual(shown, ["Dix…"])
                elif early_end:
                    await asyncio.to_thread(sink.confirm, session, 0, ended=True)
                    await reply.playback
                    self.assertEqual(reply.position, 20)
                    self.assertEqual(shown, ["Dix…"])
                else:
                    await asyncio.to_thread(sink.confirm, session, 60, ended=True)
                    await reply.playback
                    self.assertEqual(shown, ["Dix, onze."])
                await provider.engine.request("answer", "Quelle suite ?")
                self.assertEqual(
                    model.calls[-1].messages[1].content,
                    "Dix" if stop or early_end else "Dix, onze.",
                )
                self.assertIsNone(provider.failed)
            finally:
                await channel.end_session(session)

    async def test_delayed_recognition_keeps_reply_until_the_channel_reports_a_cut(self):
        await self.run_buffered(observe=False, stop=True)

    async def test_stop_after_eor_does_not_commit_queued_words(self):
        await self.run_buffered(observe=True, stop=True)

    async def test_early_device_end_retains_only_the_acknowledged_part(self):
        await self.run_buffered(observe=True, stop=False, early_end=True)

    async def test_threaded_playback_confirmation_finishes_the_response_once(self):
        await self.run_buffered(observe=True, stop=False)


class LifecycleTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.engine = AsyncMock()
        self.engine.request.return_value = "Dix, onze."
        self.stt = AsyncMock()
        self.stt.transcribe.return_value = SimpleNamespace(text="Stop !")
        self.provider = DuplexProvider(
            self.engine,
            self.stt,
            Synthesizer(),
            EnergyVADProvider(silence_threshold_ms=40, min_speech_duration_ms=120, speech_pad_ms=0),
        )
        self.session = SimpleNamespace(id="a")
        await self.provider.connect(self.session)
        self.addAsyncCleanup(self.provider.close)

    def operations(self):
        return [call.args[0] for call in self.engine.request.await_args_list]

    async def test_stop_signals_immediately_even_when_the_driver_fails(self):
        provider = self.provider
        blocked, release, cut = asyncio.Event(), asyncio.Event(), asyncio.Event()
        reply = provider.active = Reply("Dix, onze.", WORDS, sent=960)

        async def request(op, *args, **kwargs):
            if op == "end_overlap":
                blocked.set()
                await release.wait()
                raise RuntimeError("driver failure")

        self.engine.request.side_effect = request
        provider.on_speech_start(lambda s: cut.set())
        provider.queue.put_nowait(utterance(reply))
        await asyncio.wait_for(blocked.wait(), 1)
        self.assertTrue(cut.is_set() and reply.cut)
        release.set()
        await asyncio.wait_for(provider.failure.wait(), 1)
        self.assertEqual(str(provider.failed), "driver failure")

    async def test_external_interrupt_and_voice_stop_sync_once(self):
        provider = self.provider
        reply = provider.active = Reply("Dix, onze.", WORDS, sent=1920)
        provider.on_speech_start(lambda s: provider.truncate_audio(s, 20))
        first = asyncio.create_task(provider.interrupt(self.session))
        await asyncio.sleep(0)
        provider.queue.put_nowait(utterance(reply))
        await asyncio.wait_for(asyncio.gather(first, provider.queue.join()), 1)
        self.assertEqual(self.operations().count("sync"), 1)
        self.engine.request.assert_awaited_with("sync", "Dix")
        self.assertIsNone(provider.failed)

    async def test_vad_false_start_abandons_preview_then_handles_next_turn(self):
        provider = self.provider
        voice, silence = b"\x00\x20" * 320, bytes(640)
        preview = asyncio.Event()

        async def request(op, *args):
            if op == "preview":
                preview.set()
            return "Dix, onze."

        self.engine.request.side_effect = request
        self.stt.transcribe.return_value = SimpleNamespace(text="Compte.")
        for block in [voice] + [silence] * 4:
            await provider.send_audio(self.session, block)
        abandoned = provider.current
        await asyncio.wait_for(preview.wait(), 1)
        for block in [voice] * 10 + [silence] * 4:
            await provider.send_audio(self.session, block)
        await asyncio.wait_for(provider.queue.join(), 1)
        self.assertTrue(abandoned.abandoned)
        self.assertEqual(self.operations(), ["reset", "preview", "cancel", "answer"])

    async def test_callback_disconnect_stops_before_answer_and_releases_original_queue(self):
        provider = self.provider
        self.stt.transcribe.return_value = SimpleNamespace(text="Bonjour !")
        provider.on_transcription(lambda session, *_: provider.disconnect(session))
        audio = Mock()
        provider.on_audio(audio)
        queue, worker = provider.queue, provider.worker
        queue.put_nowait(utterance())
        await asyncio.wait_for(asyncio.gather(queue.join(), worker), 1)
        self.assertEqual(self.operations(), ["reset"])
        self.assertIsNone(provider.failed)
        audio.assert_not_called()

    async def test_reconnect_waits_for_previous_worker_cleanup(self):
        provider = self.provider
        busy, cancelled, release = asyncio.Event(), asyncio.Event(), asyncio.Event()

        async def recognize(audio):
            busy.set()
            try:
                await asyncio.Event().wait()
            finally:
                cancelled.set()
                await release.wait()

        self.stt.transcribe.side_effect = recognize
        provider.queue.put_nowait(utterance())
        await asyncio.wait_for(busy.wait(), 1)
        disconnect = asyncio.create_task(provider.disconnect(self.session))
        await asyncio.wait_for(cancelled.wait(), 1)
        next_session = SimpleNamespace(id="b")
        connect = asyncio.create_task(provider.connect(next_session))
        await asyncio.sleep(0)
        release.set()
        await asyncio.wait_for(asyncio.gather(disconnect, connect), 1)
        self.stt.transcribe.side_effect = None
        provider.queue.put_nowait(utterance())
        await asyncio.wait_for(provider.queue.join(), 1)
        self.assertIs(provider.session, next_session)
        self.assertFalse(provider.worker.done())
        self.assertIsNone(provider.failed)

    async def test_oversize_utterance_does_not_reach_the_recognizer(self):
        provider = self.provider
        errors = []
        provider.on_error(lambda s, code, message: errors.append(code))
        await provider.send_audio(self.session, b"\x00\x20" * 320)
        await provider.send_audio(self.session, b"\x00\x20" * 480000)
        await asyncio.wait_for(provider.queue.join(), 1)
        self.assertEqual(errors, ["duration"])
        self.assertIsNone(provider.current)
        self.stt.transcribe.assert_not_awaited()
        provider.queue.put_nowait(utterance())
        await asyncio.wait_for(provider.queue.join(), 1)
        self.stt.transcribe.assert_awaited_once()

    async def test_overlap_vote_uses_confirmed_audio_instead_of_sent_audio(self):
        provider = self.provider
        reply = provider.active = Reply("Dix, onze.", WORDS, sent=3840, played_ms=20)
        self.stt.transcribe.return_value = SimpleNamespace(text="Explique pourquoi.")
        self.engine.request.return_value = "CONTINUE"
        provider.queue.put_nowait(utterance(reply))
        await asyncio.wait_for(provider.queue.join(), 1)
        self.engine.request.assert_any_await(
            "overlap", "Explique pourquoi.", heard="Dix", rest=", onze."
        )
        self.assertFalse(reply.cut)

    async def test_close_waits_for_in_progress_connect(self):
        provider = self.provider
        await provider.close()
        entered, release = asyncio.Event(), asyncio.Event()

        async def reset(*args):
            entered.set()
            await release.wait()

        self.engine.request.side_effect = reset
        session = SimpleNamespace(id="next")
        connecting = asyncio.create_task(provider.connect(session))
        await asyncio.wait_for(entered.wait(), 1)
        closing = asyncio.create_task(provider.close())
        await asyncio.sleep(0)
        release.set()
        await asyncio.wait_for(asyncio.gather(connecting, closing), 1)
        self.assertIsNone(provider.session)
        self.assertIsNone(provider.worker)


class EndOfPlaybackTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.engine = AsyncMock()
        self.stt = AsyncMock()
        self.session = SimpleNamespace(id="tail")
        self.provider = DuplexProvider(
            self.engine, self.stt, Synthesizer(), Mock(), transport=BufferedTransport()
        )
        await self.provider.connect(self.session)
        self.addAsyncCleanup(self.provider.close)
        self.reply = self.provider.active = Reply(
            "J'étais à quatorze.",
            [
                {"word": "J'étais", "start": 0, "end": 0.5},
                {"word": "à", "start": 0.5, "end": 0.7},
                {"word": "quatorze", "start": 0.7, "end": 1.2},
            ],
            sent=57600,
            sent_all=True,
            output_ended=True,
        )
        self.requests = []
        self.texts = []
        self.provider.on_transcription(lambda s, text, role, final: self.texts.append((role, text)))
        self.drain_on_vote = False
        self.engine.request.side_effect = self.request

    async def request(self, op, text="", **kwargs):
        self.requests.append((op, text))
        if op == "overlap" and self.drain_on_vote:
            await self.provider._finish(self.session, self.reply)
        return {"overlap": "CONTINUE", "answer": "Quinze, seize."}.get(op, "")

    async def recognize(self, *texts, drain_at=None):
        turn = Utterance(bytearray(32000), during=self.reply)
        remaining = iter(enumerate(texts))

        async def transcribe(audio):
            index, text = next(remaining)
            if index == drain_at:
                await self.provider._finish(self.session, self.reply)
            if not turn.final:
                turn.final = index == len(texts) - 2
                turn.ready.set()
            return SimpleNamespace(text=text)

        self.stt.transcribe.side_effect = transcribe
        turn.final = len(texts) == 1
        turn.ready.set()
        self.provider.queue.put_nowait(turn)
        await asyncio.wait_for(self.provider.queue.join(), 1)
        self.assertIsNone(self.provider.failed)
        self.assertFalse(self.reply.cut)
        self.assertNotIn("sync", [op for op, _ in self.requests])

    async def test_resume_spoken_at_the_end_of_the_answer_is_not_lost(self):
        resume = "Ok, tu peux continuer."
        await self.recognize("Oui.", "Ok, du coup...", resume, resume, drain_at=0)
        self.assertEqual(self.texts, [("assistant", self.reply.text), ("user", resume)])
        self.assertEqual([t for op, t in self.requests if op == "answer"], [resume])
        self.assertNotIn("overlap", [op for op, _ in self.requests])

    async def test_continue_vote_returning_after_drain_cannot_veto_a_final_request(self):
        self.drain_on_vote = True
        await self.recognize("Quelle était ma question ?")
        self.assertEqual([op for op, _ in self.requests], ["overlap", "end_overlap", "answer"])

    async def test_short_resume_is_a_request_once_the_response_finishes(self):
        await self.recognize("Ok, continue.", drain_at=0)
        self.assertIn(("answer", "Ok, continue."), self.requests)

    async def test_late_acknowledgements_and_echo_are_still_ignored(self):
        for final in ("Oui, oui.", "Ok.", "À quatorze."):
            await self.recognize("Ok, du coup...", final, drain_at=0)
        self.assertEqual(self.texts, [("assistant", self.reply.text)])
        self.assertFalse(any(op in {"answer", "preview"} for op, _ in self.requests))

    async def test_keep_counting_when_the_agent_is_still_speaking(self):
        await self.recognize("Ok, tu peux continuer.")
        self.assertIs(self.provider.active, self.reply)
        self.assertEqual([op for op, _ in self.requests], ["overlap", "end_overlap"])
