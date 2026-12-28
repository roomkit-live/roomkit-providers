"""Exercise the optional adapters through the same calls used by the video pipeline."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from roomkit.recorder import MediaRecordingConfig, RecordingTrack
from roomkit.video import VideoFrame, VideoRecordingConfig, VideoSession
from roomkit.voice.pipeline.recorder import RecordingEncryption
from roomkit_copies import definitions
from roomkit_providers.video import (
    OpenCVVideoRecorder,
    PyAVMediaRecorder,
    PyAVVideoDecoder,
    PyAVVideoEncoder,
    PyAVVideoRecorder,
    PyAVVideoResizer,
    _storage,
)


def session() -> VideoSession:
    return VideoSession(id="camera", participant_id="guest", channel_id="video", room_id="demo")


def red_frame() -> VideoFrame:
    return VideoFrame(data=bytes([0, 0, 255]) * (64 * 32), codec="raw_bgr24", width=64, height=32)


class FileTests(unittest.TestCase):
    def test_shared_private_rules_match_the_sdk(self) -> None:
        from roomkit.recorder import base as media
        from roomkit.voice.pipeline.recorder import base as audio

        rules = definitions(_storage)
        for name in ("_PLAIN_FORMAT", "_URL_SCHEME", "safe_filename", "validate_recording_format"):
            self.assertEqual(rules[name], definitions(media)[name])
        self.assertEqual(
            rules["encrypt_finished_recording"], definitions(audio)["encrypt_finished_recording"]
        )

    def test_opencv_assigns_distinct_paths_even_before_the_first_frame(self) -> None:
        with (
            tempfile.TemporaryDirectory() as directory,
            patch("roomkit_providers.video._opencv._import_cv2"),
        ):
            recorder = OpenCVVideoRecorder()
            config = VideoRecordingConfig(storage=directory)
            first, second = (recorder.start(session(), config) for _ in range(2))
            self.assertNotEqual(first.path, second.path)
            self.assertIn(first.id, first.path)
            recorder.close()

    def test_refuse_nonlocal_paths_before_writing(self) -> None:
        for path in ("https://example.org", "file:///tmp", "../other"):
            with self.subTest(path=path), self.assertRaises(ValueError):
                _storage.validate_storage_path(path)


@unittest.skipUnless(importlib.util.find_spec("av"), "install the video extra")
class VideoTests(unittest.TestCase):
    def test_resize_and_h264_round_trip(self) -> None:
        encoder = PyAVVideoEncoder()
        decoder = PyAVVideoDecoder()
        self.addCleanup(encoder.close)
        self.addCleanup(decoder.close)
        resized = PyAVVideoResizer(32, 16).resize(red_frame())
        for index in range(3):
            nals = encoder.encode(resized)
            data = nals[0] if len(nals) == 1 else b"".join(b"\0\0\0\1" + nal for nal in nals)
            frame = decoder.decode(VideoFrame(data=data, keyframe=index == 0))
            self.assertIsNotNone(frame)
            assert frame
            self.assertEqual((frame.width, frame.height), (32, 16))
            self.assertGreater(frame.data[0], 220)
            self.assertLess(frame.data[2], 20)

    def test_video_rejects_playlists_before_creating_files(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            config = VideoRecordingConfig(storage=directory, format="m3u8")
            with self.assertRaisesRegex(ValueError, "single-file"):
                PyAVVideoRecorder().start(session(), config)
            self.assertEqual(list(Path(directory).iterdir()), [])

    def test_record_camera_and_decode(self) -> None:
        import av

        with tempfile.TemporaryDirectory() as directory:
            recorder = PyAVVideoRecorder()
            config = VideoRecordingConfig(storage=directory, codec="libx264")
            handle = recorder.start(session(), config)
            for _ in range(3):
                recorder.tap_frame(handle, red_frame())
            result = recorder.stop(handle)
            with av.open(result.url) as movie:
                self.assertEqual(len(list(movie.decode(video=0))), 3)

    def test_close_discards_plaintext_if_encryption_fails(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            encryption = unittest.mock.Mock(spec=RecordingEncryption)
            encryption.encrypt_file.side_effect = ValueError("no key")
            recorder = PyAVVideoRecorder()
            config = VideoRecordingConfig(storage=directory, codec="libx264", encryption=encryption)
            handle = recorder.start(session(), config)
            recorder.tap_frame(handle, red_frame())
            with self.assertLogs(level="ERROR"):
                recorder.close()
            encryption.encrypt_file.assert_called_once_with(handle.path)
            self.assertEqual(list(Path(directory).iterdir()), [])

    def test_room_keeps_audio_even_when_camera_never_starts(self) -> None:
        import av

        with tempfile.TemporaryDirectory() as directory:
            recorder = PyAVMediaRecorder()
            config = MediaRecordingConfig(storage=directory, storage_encrypted_at_rest=True)
            handle = recorder.on_recording_start(config)
            audio = RecordingTrack(
                id="a", kind="audio", channel_id="mic", codec="pcm_s16le", sample_rate=16000
            )
            video = RecordingTrack(id="v", kind="video", channel_id="cam", codec="raw_rgb24")
            recorder.on_track_added(handle, video)
            recorder.on_track_added(handle, audio)
            recorder.on_data(handle, audio, bytes(32000), 0)
            result = recorder.on_recording_stop(handle)
            with av.open(result.url) as movie:
                self.assertEqual([stream.type for stream in movie.streams], ["audio"])
                self.assertGreaterEqual(sum(f.samples for f in movie.decode(audio=0)), 16000)
