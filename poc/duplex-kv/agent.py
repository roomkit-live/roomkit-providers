"""Agent vocal local, avec Cohere Transcribe 2, Gemma 4 E4B et Phonon."""

from __future__ import annotations

import argparse
import asyncio
import os
from contextlib import AsyncExitStack
from pathlib import Path

from replay import ClockedTransport, check, read_pcm
from roomkit import RealtimeVoiceChannel, RoomKit
from roomkit.voice import AudioChunk, VoiceSession
from roomkit.voice.realtime.mock import MockRealtimeTransport
from roomkit_providers.local_audio import LocalAudioBackend
from roomkit_providers.pipeline.aec import WebRTCAECProvider
from roomkit_providers.pipeline.vad import SherpaOnnxVADConfig, SherpaOnnxVADProvider
from roomkit_providers.realtime.duplex import DuplexProvider
from roomkit_providers.realtime.duplex_cpp import DuplexCppEngine
from roomkit_providers.tts.phonon import PhononTTSConfig, PhononTTSProvider

MAX_TOKENS = 128  # Le comptage de 1 à 30 en toutes lettres dépasse 80 jetons.
PROMPT = (
    "Tu es un assistant vocal. Réponds en français et reste bref. "
    "Exécute directement la demande, même formulée comme une question polie. "
    "Pour compter, énonce uniquement les nombres en toutes lettres jusqu'au dernier demandé. "
    "Si on te demande de poursuivre un comptage interrompu, reprends au nombre suivant. "
    "Si la personne demande un seul mot, prononce uniquement ce mot."
)


def log_text(_: VoiceSession, text: str, role: str, final: bool) -> None:
    if final:
        print("Toi " if role == "user" else "Agent ", text)


async def run(args: argparse.Namespace) -> None:
    from roomkit_providers.stt.mlx_audio import MLXAudioSTTProvider

    root = args.assets.resolve(strict=True)
    print("Chargement local de Cohere Transcribe 2, Gemma 4 E4B et Phonon…")
    models = args.models.resolve(strict=True)
    async with AsyncExitStack() as stack:
        brain = DuplexCppEngine(
            args.model or models / "gemma-4-E4B_q4_0-it.gguf",
            models / "build/libduplex.dylib",
            models / "DuplexKit",
            max_tokens=MAX_TOKENS,
        )
        stack.push_async_callback(brain.close)
        stt = MLXAudioSTTProvider(
            root / "cohere-2", root / ".venv-cohere/bin/python", language="fr"
        )
        stack.push_async_callback(stt.close)
        aligner = MLXAudioSTTProvider(
            root / "cohere-2",
            root / ".venv-cohere/bin/python",
            language="fr",
            transcript_mode="verbatim",
            word_timestamps=True,
        )
        stack.push_async_callback(aligner.close)
        tts = PhononTTSProvider(PhononTTSConfig(model=str(root / "phonon"), language="fr"))
        stack.push_async_callback(tts.close)
        vad = SherpaOnnxVADProvider(
            SherpaOnnxVADConfig(
                model=str(root / "ten-vad.onnx"),
                threshold=0.35,
                # Allow the short pause between "stop" and a replacement request.
                silence_threshold_ms=840,
                speech_pad_ms=480,
                min_speech_duration_ms=0,
                sherpa_min_speech_duration=0.06,
            )
        )
        stack.callback(vad.close)
        await asyncio.gather(stt.warmup(), aligner.warmup(), tts.warmup())
        probe = AudioChunk(data=read_pcm(root / "samples/paris.wav"), sample_rate=16000)
        _, sample = await asyncio.gather(stt.transcribe(probe), aligner.transcribe(probe))
        if not sample.words:
            raise RuntimeError("Cohere n’a renvoyé aucun horodatage.")
        if args.trace:
            print("Horodatages Cohere", sample.words)
        if args.test:
            transport = ClockedTransport()
        else:
            if args.test_echo:
                import sys
                from unittest.mock import patch

                from replay_echo import Devices

                devices = Devices()
                stack.enter_context(patch.dict(sys.modules, {"sounddevice": devices}))
                print("Micro et haut-parleurs simulés avec retour d’écho.")
            else:
                print("Ouverture du micro et de la sortie audio.")
            print("Mode casque." if args.casque else "Annulation d’écho active.")
            transport = LocalAudioBackend(
                input_sample_rate=16000,
                output_sample_rate=24000,
                block_duration_ms=20,
                input_device=args.entree,
                output_device=args.sortie,
                aec=None if args.casque else WebRTCAECProvider(sample_rate=16000),
                mute_mic_during_playback=False,
                rt_prebuffer_ms=60,
            )

        provider = DuplexProvider(
            brain,
            stt,
            tts,
            vad,
            aligner=aligner,
            transport=transport,
            trace=print if args.trace else None,
            echo_floor=0 if args.casque or args.test else 50,
        )
        provider.on_transcription(log_text)
        provider.on_speech_start(lambda _: print("Je t’écoute…"))
        provider.on_speech_end(lambda _: print("Parole terminée."))
        provider.on_error(lambda _, code, message: print(f"{code} — {message}"))

        kit = await stack.enter_async_context(RoomKit())
        channel = RealtimeVoiceChannel(
            "voice",
            provider=provider,
            transport=transport,
            system_prompt=PROMPT,
            input_sample_rate=16000,
            output_sample_rate=24000,
        )
        kit.register_channel(channel)
        await kit.create_room(room_id="local")
        await kit.attach_channel("local", "voice")
        session = await channel.start_session("local", "user", connection=None)
        stack.push_async_callback(channel.end_session, session)
        if isinstance(transport, MockRealtimeTransport):
            await check(root, models, transport, session, provider)
        elif args.test_echo:
            await devices.check(root, models, provider)
        else:
            print("Prêt. Parle en français. Tu peux m’interrompre. Ctrl+C pour quitter.")
            await provider.failure.wait()
            raise RuntimeError("Erreur de l’agent vocal.") from provider.failed

    if args.test_echo:
        if not devices.mic.closed or not devices.speaker.closed:
            raise RuntimeError("Périphériques simulés encore ouverts.")
        print("Essai avec écho réussi. Périphériques simulés fermés.")


if __name__ == "__main__":
    os.environ["HF_HUB_OFFLINE"] = "1"
    parser = argparse.ArgumentParser(prog="kv.command", description=__doc__)
    parser.add_argument("assets", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("models", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--model", type=Path, help="Modèle GGUF compatible avec DuplexKit")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument(
        "--test-echo", action="store_true", help="Rejouer les échanges avec un écho simulé"
    )
    modes.add_argument("--test", action="store_true", help="Essai sans micro ni haut-parleurs")
    parser.add_argument(
        "--casque", action="store_true", help="Désactiver l’annulation d’écho avec un casque"
    )
    parser.add_argument(
        "--trace",
        action="store_true",
        help="Afficher les décisions, transcriptions partielles et coupures",
    )
    parser.add_argument(
        "--peripheriques", action="store_true", help="Lister les périphériques audio"
    )
    parser.add_argument("--entree", type=int, help="Numéro de l’entrée audio")
    parser.add_argument("--sortie", type=int, help="Numéro de la sortie audio")
    options = parser.parse_args()
    if options.test_echo and (options.casque or options.peripheriques):
        parser.error("--test-echo utilise des périphériques simulés avec annulation d’écho")
    if options.peripheriques:
        import sounddevice

        print(sounddevice.query_devices())
    else:
        try:
            asyncio.run(run(options))
        except KeyboardInterrupt:
            print("\nSession fermée.")
