"""Offline regression tests for overlap, interruption and the playback cursor."""

from __future__ import annotations

import asyncio
import unittest
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

from roomkit_providers.realtime._duplex_alignment import heard_prefix, recent_words, spoken
from roomkit_providers.realtime._duplex_dialogue import (
    acknowledgement,
    explicit_stop,
    give_floor,
    overlap_text,
    stop_only,
)
from roomkit_providers.realtime.duplex import DuplexProvider, Reply, Utterance


class PolicyTests(unittest.TestCase):
    def test_backchannel_then_correction(self):
        self.assertTrue(acknowledgement("Oui, oui."))
        self.assertFalse(give_floor("Oui, oui.", "YIELD", True))
        self.assertFalse(give_floor("D’accord.", "HOLD", True))
        self.assertTrue(give_floor("Oui, mais attends.", "YIELD", False))
        self.assertTrue(give_floor("Stop !", "CONTINUE", False))
        self.assertTrue(stop_only("Stop !"))
        self.assertFalse(stop_only("Stop, dis seulement bleu."))
        self.assertFalse(give_floor("Plus…", "YIELD", False))
        self.assertTrue(give_floor("Plus lentement.", "STEER", False))

    def test_distinguish_related_speech_from_echo(self):
        recent = spoken("Sept, huit, neuf, dix")
        for text in (
            "Ouï, ouiii",
            "Oui, oui, merci.",
            "Oui oui oui.",
            "Sept, huit, oui",
            "7, 8, 9, 10.",
        ):
            self.assertEqual(overlap_text(text, recent, final=True), "", text)
        self.assertEqual(overlap_text("7, 8, stop !", recent, final=False), "stop !")
        self.assertEqual(overlap_text("Oui, oui, stop.", recent, final=False), "stop.")
        for text in ("Quatre, cinq.", "Oui, mais recommence.", "Ne t’arrête pas.", "Sept."):
            self.assertEqual(overlap_text(text, recent, final=True), text)
        self.assertFalse(give_floor("Deux, trois.", "CONTINUE", True))
        self.assertTrue(give_floor("Oui, mais explique pourquoi.", "CONTINUE", True))
        self.assertEqual(overlap_text("Oui, mais attends !", recent, final=False), "attends !")

    def test_isolated_stop_survives_a_short_unrecognized_lead_in(self):
        for text, expected in (
            ("Allez, top, stop.", "stop."),
            ("Tarantel, stop !", "stop !"),
            ("Un instant, STOP, dis seulement bleu.", "STOP, dis seulement bleu."),
            ("Hé toi, stop", "stop"),
        ):
            for final in (False, True):
                command = overlap_text(text, [], final=final)
                self.assertEqual(command, expected)
                self.assertTrue(explicit_stop(command))

    def test_pronominal_stop_commands_do_not_prompt_an_answer(self):
        for text in ("Ok, arrête-toi.", "Arrêtez-vous !"):
            command = overlap_text(text, [], final=True)
            self.assertTrue(explicit_stop(command))
            self.assertTrue(stop_only(command))
        self.assertFalse(stop_only("Arrête-toi, où en étais-tu ?"))

    def test_stop_mentions_and_negations_are_not_immediate_commands(self):
        for text in (
            "Explique le mot stop.",
            "Explique le panneau stop.",
            "Je dis « stop ».",
            "Il dit, « stop ».",
            "On roule non-stop.",
            "Ok, stop-motion.",
            "Arrête pas.",
            "Ne t’arrête pas.",
            "Ne dis pas stop.",
            "Ne dis pas, stop !",
            "Le mot, stop.",
            "Ok avec toi.",
            "Je répète, stop est un mot anglais.",
            "Un exemple, le mot stop !",
        ):
            with self.subTest(text=text):
                self.assertFalse(explicit_stop(overlap_text(text, [], final=True)))

    def test_echo_window_excludes_old_and_future_words(self):
        words = [
            {"word": "7", "start": 0.1, "end": 0.4},
            {"word": "8", "start": 1.3, "end": 1.6},
            {"word": "neuf", "start": 1.8, "end": 2.2},
            {"word": "10", "start": 2.2, "end": 2.5},
        ]
        self.assertEqual(recent_words(words, 2000, 600), ["huit", "neuf"])

    def test_eleven_across_digits_and_spoken_numbers(self):
        transcript = [
            {"word": "dix,", "end": 4.48},
            {"word": "onze,", "end": 4.96},
            {"word": "douze.", "end": 5.44},
        ]
        self.assertEqual(heard_prefix("10, 11, 12.", transcript, 4959), "10")
        self.assertEqual(heard_prefix("10, 11, 12.", transcript, 4960), "10, 11")
        inverse = [dict(w, word=str(n)) for n, w in enumerate(transcript, 10)]
        self.assertEqual(heard_prefix("Dix, onze, douze.", inverse, 4960), "Dix, onze")

    def test_number_components_commit_together(self):
        for number, french in (
            ("17", "dix-sept"),
            ("21", "vingt et un"),
            ("71", "soixante et onze"),
            ("80", "quatre-vingts"),
            ("91", "quatre-vingt-onze"),
            ("200", "deux cents"),
            ("999", "neuf cent quatre-vingt-dix-neuf"),
        ):
            self.assertEqual(spoken(number), spoken(french))
        words = [{"word": "seize", "end": 1}, {"word": "dix", "end": 2}, {"word": "sept", "end": 3}]
        for source in ["16, 17", "seize, dix-sept"]:
            self.assertEqual(heard_prefix(source, words, 2000), source.split(",")[0])
            self.assertEqual(heard_prefix(source, words, 3000), source)
        self.assertEqual(
            heard_prefix("vingt et un", [{"word": "21", "end": 1}], 1000), "vingt et un"
        )

    def test_use_only_completed_words_in_original_text(self):
        text = "Un, deux, trois."
        words = [
            {"word": "1,", "end": 0.32},
            {"word": "deux", "end": 0.72},
            {"word": "trois.", "end": 1.2},
        ]
        self.assertEqual(heard_prefix(text, words, 0), "")
        self.assertEqual(heard_prefix(text, words, 719), "Un")
        self.assertEqual(heard_prefix(text, words, 720), "Un, deux")
        self.assertEqual(heard_prefix(text, words, 1300), "Un, deux, trois")
        for bad in (
            {"word": "cinq", "end": 0.6},
            {"word": "deux", "end": 0.1},
            {"word": "deux", "end": float("nan")},
            {},
        ):
            self.assertEqual(heard_prefix(text, [words[0], bad], 1300), "Un")

    def test_reported_zero_is_respected_and_playback_is_bounded(self):
        reply = Reply(
            "Un, deux.", [{"word": "un", "end": 0.32}, {"word": "deux", "end": 0.7}], sent=480 * 48
        )
        reply.position = 0
        self.assertEqual(reply.prefix(), "")
        reply.position = 1500
        self.assertEqual(reply.prefix(), "Un")
        reply.position = None
        self.assertEqual(reply.prefix(), "")


class ProviderTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.brain = AsyncMock()
        self.brain.request.return_value = "YIELD"
        self.stt = AsyncMock()
        self.provider = DuplexProvider(self.brain, self.stt, AsyncMock(), Mock())
        self.session = SimpleNamespace(id="a")
        self.provider.session = self.session
        self.reply = Reply(
            "Un, deux.", [{"word": "un", "end": 0.32}, {"word": "deux", "end": 0.7}], sent=48000
        )
        self.provider.active = self.reply
        self.events = []

        async def cut(session):
            self.events.append("cut")
            await self.provider.truncate_audio(session, 450)

        self.provider.on_speech_start(cut)
        self.provider.on_transcription(
            lambda _, text, role, final: self.events.append((role, text))
        )

    async def say(self, text):
        self.stt.transcribe.return_value = SimpleNamespace(text=text)
        turn = Utterance(bytearray(640), final=True)
        turn.ready.set()
        await asyncio.wait_for(self.provider._listen(self.session, turn), 1)

    async def sequence(self, *texts):
        turn = Utterance(bytearray(32000), during=self.reply)
        remaining = iter(texts)

        def update():
            turn.pcm.extend(bytes(7680))
            turn.final = len(results) == len(texts) - 1
            turn.ready.set()

        results = []

        async def next_hypothesis(audio):
            results.append(self.reply.cut)
            if not turn.final:
                asyncio.get_running_loop().call_soon(update)
            return SimpleNamespace(text=next(remaining))

        self.stt.transcribe.side_effect = next_hypothesis
        update()
        await asyncio.wait_for(self.provider._listen(self.session, turn), 1)
        return results

    async def test_transient_guess_and_echo_do_not_stop_or_restart(self):
        for texts in [
            ("C’est une…", "Oui.", "Oui, oui."),
            ("1, 2, oui.", "Un, deux.", "Un, deux."),
            ("Oui, oui", "Oui, oui, je...", "Oui, oui merci."),
        ]:
            await self.sequence(*texts)
            self.assertIs(self.provider.active, self.reply)
            self.assertFalse(self.reply.cut)
            self.assertFalse(self.events)
            operations = [call.args[0] for call in self.brain.request.await_args_list]
            self.assertTrue(set(operations) <= {"overlap", "end_overlap"})

    async def test_explicit_stop_after_ack_is_immediate(self):
        observations = await self.sequence("Oui, oui.", "Oui, oui, stop.", "Stop !")
        self.assertEqual(observations, [False, False, True])
        self.assertEqual(self.events, ["cut", ("assistant", "Un…"), ("user", "Stop !")])

    async def test_first_isolated_stop_cuts_once_even_when_the_lead_in_changes(self):
        self.brain.request.return_value = "CONTINUE"
        observations = await self.sequence(
            "Voilà.",
            "Ah, d'accord.",
            "D'accord.",
            "T'as vu le temps ?",
            "Allez, top, stop.",
            "Tarantel, stop.",
            "Tarantel, stop !",
            "Tarantel, stop !",
        )
        self.assertEqual(observations, [False] * 5 + [True] * 3)
        self.assertEqual(self.events, ["cut", ("assistant", "Un…"), ("user", "stop !")])
        ops = [call.args[0] for call in self.brain.request.await_args_list]
        self.assertEqual(ops.count("sync"), 1)
        self.assertNotIn("answer", ops)
        self.assertFalse(
            any(
                call.args[0] == "overlap" and "stop" in call.args[1].lower()
                for call in self.brain.request.await_args_list
            )
        )

    async def test_a_request_to_keep_going_does_not_cut_on_a_yield_vote(self):
        for text in ("Ne t’arrête pas.", "Arrête pas !", "Ok, arrête pas."):
            await self.sequence(text, text, text)
            self.assertFalse(self.reply.cut)
            self.assertFalse(self.events)

    async def test_stable_correction_interrupts_before_end_of_turn(self):
        checks = await self.sequence("Oui.", "Oui mais…", "Oui mais change de sujet.", "Stop !")
        self.assertEqual(checks, [False, False, False, True])
        self.assertTrue(self.reply.cut)
        self.assertEqual(self.events.count("cut"), 1)

    async def test_ack_then_stop_then_late_position(self):
        await self.say("Oui, oui.")
        self.assertFalse(self.reply.cut)
        self.assertEqual(self.events, [])
        await self.say("Stop !")
        self.assertTrue(self.reply.cut)
        self.assertIsNone(self.provider.active)
        self.assertEqual(self.events, ["cut", ("assistant", "Un…"), ("user", "Stop !")])
        self.brain.request.assert_awaited_with("sync", "Un")
        await self.provider.truncate_audio(self.session, 999)
        self.assertEqual(self.reply.position, 450)

    async def test_confirmed_end_of_eleven_controls_memory_and_visible_text(self):
        for position, expected in ((4959, "10"), (4960, "10, 11")):
            self.events.clear()
            self.reply = self.provider.active = Reply(
                "10, 11, 12.",
                [
                    {"word": "dix,", "end": 4.48},
                    {"word": "onze,", "end": 4.96},
                    {"word": "douze.", "end": 5.44},
                ],
                sent=5500 * 48,
            )

            async def report(session, measured=position):
                await self.provider.truncate_audio(session, measured)
                await self.provider.truncate_audio(session, 5500)

            self.provider._speech_start_callbacks.clear()
            self.provider.on_speech_start(report)
            await self.say("Stop")
            self.brain.request.assert_awaited_with("sync", expected)
            self.assertEqual(self.events, [("assistant", expected + "…"), ("user", "Stop")])

    async def test_no_position_before_audio_is_played(self):
        self.reply.sent = 0
        await self.say("Stop")
        self.brain.request.assert_awaited_with("sync", "")
        self.assertEqual(self.events, ["cut", ("user", "Stop")])

    async def test_no_playback_confirmation_does_not_guess_from_sent_bytes(self):
        self.provider._speech_start_callbacks.clear()
        await self.say("Stop")
        self.brain.request.assert_awaited_with("sync", "")
        self.assertEqual(self.events, [("user", "Stop")])

    async def test_swappable_pipeline_and_no_aligner(self):
        from roomkit.voice import AudioChunk

        class Synthesizer:
            async def synthesize_stream(self, text, *, voice=None):
                assert (text, voice) == ("Bonjour !", "local")
                yield AudioChunk(data=bytes(640), sample_rate=16000)

        self.provider.active = None
        self.provider.session = None
        self.provider.tts = Synthesizer()
        blocks = []
        self.provider.on_audio(lambda _, block: blocks.append(block))
        self.brain.request.return_value = "Bonjour !"
        await self.provider.connect(self.session, voice="local")
        try:
            with self.assertRaises(ValueError):
                await self.provider.connect(SimpleNamespace(id="other"))
            await self.say("Salut.")
            await self.provider.active.playback
            self.assertEqual([len(b) for b in blocks], [960])
            self.assertIn(("assistant", "Bonjour !"), self.events)
            self.brain.request.assert_awaited_with("answer", "Salut.")
        finally:
            await self.provider.close()
        self.assertIsNone(self.provider.session)
        self.provider.vad.reset.assert_called_once_with("a")

    async def test_interrupt_while_synthesizer_is_blocked(self):
        started = asyncio.Event()

        async def blocked(text, *, voice=None):
            started.set()
            await asyncio.Event().wait()
            yield

        self.provider.tts.synthesize_stream = blocked
        self.reply.sent = 0
        self.reply.playback = asyncio.create_task(self.provider._play(self.session, self.reply))
        await started.wait()
        await asyncio.wait_for(self.provider.interrupt(self.session), timeout=1)
        self.assertTrue(self.reply.playback.done())
        self.brain.request.assert_awaited_with("sync", "")


class TextProviderTests(unittest.IsolatedAsyncioTestCase):
    async def test_only_finals_and_heard_history_reach_the_text_model(self):
        from roomkit.providers.ai.mock import MockAIProvider
        from roomkit_providers.realtime.duplex import DuplexAIEngine

        provider = MockAIProvider(responses=["Dix, onze, douze.", "Onze.", "Bonjour."])
        engine = DuplexAIEngine(provider)
        await engine.request("reset", "Français")
        await engine.request("preview", "Comptez")
        await engine.request("cancel")
        self.assertFalse(provider.calls)
        self.assertEqual(await engine.request("answer", "Compte."), "Dix, onze, douze.")
        self.assertEqual(await engine.request("overlap", "Attends."), "HOLD")
        self.assertEqual(len(provider.calls), 1)
        with self.assertRaises(ValueError):
            await engine.request("sync", "douze")
        await engine.request("sync", "Dix, onze")
        await engine.request("answer", "Où en étais-tu ?")
        self.assertEqual(
            [m.content for m in provider.calls[1].messages],
            ["Compte.", "Dix, onze", "Où en étais-tu ?"],
        )
        self.assertEqual(provider.calls[1].system_prompt, "Français")
        await engine.request("reset")
        await engine.request("answer", "Bonjour.")
        self.assertEqual(len(provider.calls[2].messages), 1)
