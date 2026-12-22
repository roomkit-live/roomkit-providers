"""Exercise the host SDK, including contexts created by another provider."""

from __future__ import annotations

import sys
import threading
import unittest
from unittest.mock import MagicMock, patch

from opentelemetry import trace
from opentelemetry.sdk.metrics import MeterProvider
from opentelemetry.sdk.metrics.export import InMemoryMetricReader
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import SimpleSpanProcessor
from opentelemetry.sdk.trace.export.in_memory_span_exporter import InMemorySpanExporter
from roomkit import RoomKit
from roomkit.telemetry import SpanKind, TelemetryConfig
from roomkit_providers.telemetry import OpenTelemetryProvider, PyroscopeProfiler


class Traces(unittest.TestCase):
    def setUp(self) -> None:
        self.exporter = InMemorySpanExporter()
        self.sdk = TracerProvider()
        self.addCleanup(self.sdk.shutdown)
        self.sdk.add_span_processor(SimpleSpanProcessor(self.exporter))
        self.provider = OpenTelemetryProvider(tracer_provider=self.sdk, service_name="owner")

    def test_late_child_uses_the_original_parent_only_until_reset(self) -> None:
        provider = self.provider
        parent = provider.start_span(SpanKind.VOICE_SESSION, "session", room_id="r")
        provider.end_span(parent)
        provider.end_span(parent)
        context = provider.get_span_context(parent)
        self.assertIsInstance(trace.get_current_span(context), trace.NonRecordingSpan)
        provider.start_span(
            SpanKind.CUSTOM, "late", parent_id=parent, attributes={"count": 1, "ignored": []}
        )
        provider.close()
        root, child = self.exporter.get_finished_spans()
        self.assertEqual(child.name, "roomkit.late")
        self.assertEqual(child.instrumentation_scope.name, "owner")
        self.assertEqual(child.parent.span_id, root.context.span_id)
        self.assertEqual(child.attributes["roomkit.count"], 1)
        self.assertNotIn("roomkit.ignored", child.attributes)
        self.assertEqual(root.attributes["roomkit.room_id"], "r")
        provider.reset()
        self.assertIsNone(provider.get_span_context(parent))
        self.assertEqual(provider.inject_context(parent), {})

    def test_traceparent_round_trip_to_another_tracer(self) -> None:
        other = OpenTelemetryProvider(tracer_provider=self.sdk, service_name="executor")
        self.assertIsNone(other.extract_context({}))
        parent = self.provider.start_span(SpanKind.BROADCAST, "out")
        carrier = self.provider.inject_context(parent)
        self.provider.end_span(parent)
        self.assertIn("traceparent", carrier)
        with trace.use_span(trace.get_current_span(other.extract_context(carrier))):
            child = other.start_span(SpanKind.CUSTOM, "in")
            other.set_attribute(child, "words", ["a", "b"])
            other.end_span(child, status="error", error_message="failed", attributes={"n": 2})
        root, child_span = self.exporter.get_finished_spans()
        self.assertEqual(root.context.trace_id, child_span.context.trace_id)
        self.assertTrue(child_span.parent.is_remote)
        self.assertEqual(child_span.status.status_code, trace.StatusCode.ERROR)
        self.assertEqual(child_span.events[0].name, "exception")
        self.assertEqual(child_span.attributes["roomkit.words"], "['a', 'b']")
        self.assertEqual(child_span.attributes["roomkit.n"], 2)

    def test_metrics_reach_the_applications_meter(self) -> None:
        reader = InMemoryMetricReader()
        meter = MeterProvider(metric_readers=[reader])
        self.addCleanup(meter.shutdown)
        provider = OpenTelemetryProvider(meter_provider=meter)
        provider.record_metric("speech.ttfb", 42)
        provider.record_metric("task.duration", 3, unit="s")
        provider.record_metric("requests", 2, attributes={"route": "local"})
        metrics = {
            metric.name: metric
            for resource in reader.get_metrics_data().resource_metrics
            for scope in resource.scope_metrics
            for metric in scope.metrics
        }
        self.assertEqual(metrics["speech.ttfb"].unit, "ms")
        self.assertEqual(metrics["speech.ttfb"].data.data_points[0].sum, 42)
        self.assertEqual(metrics["task.duration"].unit, "s")
        counter = metrics["requests"].data.data_points[0]
        self.assertEqual(counter.value, 2)
        self.assertEqual(counter.attributes["route"], "local")

    def test_flush_uses_a_worker_and_skips_a_second_outstanding_call(self) -> None:
        entered, released, done = threading.Event(), threading.Event(), threading.Event()

        def flush() -> None:
            entered.set()
            released.wait(5)
            done.set()

        with patch.object(self.sdk, "force_flush", side_effect=flush) as export:
            try:
                self.provider.flush()
                self.assertTrue(entered.wait(5))
                self.provider.flush()
                self.assertFalse(done.is_set())
                export.assert_called_once()
            finally:
                released.set()
                self.assertTrue(done.wait(5))

    def test_optional_dependency_error_identifies_the_extra(self) -> None:
        with patch.dict(sys.modules, {"opentelemetry": None}):
            with self.assertRaisesRegex(ImportError, r"roomkit-providers\[opentelemetry\]"):
                OpenTelemetryProvider()


class Kit(unittest.IsolatedAsyncioTestCase):
    async def test_kit_configuration_supplies_metadata(self) -> None:
        exporter = InMemorySpanExporter()
        tracer = TracerProvider()
        self.addCleanup(tracer.shutdown)
        tracer.add_span_processor(SimpleSpanProcessor(exporter))
        provider = OpenTelemetryProvider(tracer_provider=tracer)
        config = TelemetryConfig(provider=provider, metadata={"site": "local"})
        async with RoomKit(telemetry=config):
            provider.start_span(SpanKind.CUSTOM, "open")
        (span,) = exporter.get_finished_spans()
        self.assertEqual(span.attributes["roomkit.site"], "local")


class Profiling(unittest.TestCase):
    def test_optional_dependency_is_loaded_only_on_start(self) -> None:
        with patch.dict(sys.modules, {"pyroscope": None}):
            profiler = PyroscopeProfiler()
            with profiler.tag_session(room_id="r"):
                profiler.stop()
            with self.assertRaisesRegex(ImportError, "pyroscope-io"):
                profiler.start()

    def test_session_labels_leave_on_error_and_stop_is_idempotent(self) -> None:
        agent = MagicMock()
        with patch.dict(sys.modules, {"pyroscope": agent}):
            profiler = PyroscopeProfiler(tags={"site": "local"}, tenant_id="tenant")
            profiler.start()
            profiler.start()
            agent.configure.assert_called_once()
            options = agent.configure.call_args.kwargs
            self.assertEqual(options["tags"], {"site": "local"})
            self.assertEqual(options["sample_rate"], 100)
            self.assertEqual(options["tenant_id"], "tenant")
            self.assertFalse(options["detect_subprocesses"])
            with (
                self.assertRaises(ValueError),
                profiler.tag_session(
                    room_id="r", session_id="", channel_id="voice", backend="test"
                ),
            ):
                raise ValueError("example")
            agent.tag_wrapper.assert_called_once_with(
                {"room_id": "r", "channel_id": "voice", "backend": "test"}
            )
            agent.tag_wrapper.return_value.__exit__.assert_called_once()
            profiler.stop()
            profiler.stop()
            agent.shutdown.assert_called_once()

    def test_new_sdk_omits_unsupported_option_and_warns_if_requested(self) -> None:
        class Agent:
            @staticmethod
            def configure(*, application_name, server_address, sample_rate, oncpu, gil_only, tags):
                pass

            @staticmethod
            def shutdown():
                pass

        with patch.dict(sys.modules, {"pyroscope": Agent}):
            profiler = PyroscopeProfiler(detect_subprocesses=True)
            with self.assertLogs("roomkit.telemetry.pyroscope", "WARNING") as log:
                profiler.start()
            self.assertIn("detect_subprocesses", log.output[0])
            profiler.stop()
