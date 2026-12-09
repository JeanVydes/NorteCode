"""Aggregation cannot turn failed samples into faster successful runs."""
import unittest
from run import report

class ReportTest(unittest.TestCase):

    def test_failures_excluded_from_latency_not_attempts(self):
        rows = [{'case': 'x', 'elapsed_ms': 7, 'passed': True, 'turns': 3}, {'case': 'x', 'elapsed_ms': 1, 'passed': False}, {'case': 'y', 'elapsed_ms': 5, 'passed': False}]
        result = report(rows)
        self.assertEqual((result['x']['passed'], result['x']['attempts'], result['x']['p95_ms']), (1, 2, 7))
        self.assertIsNone(result['y']['p50_ms'])

class ReplayTest(unittest.TestCase):

    def test_tool_value_must_come_from_observed_result(self):
        import json, urllib.request
        from replay import Replay
        server = Replay()
        try:
            for content, expected in [('read failed', 'fixture-not-observed'), ('1: fixture-value-acf', 'fixture-value-acf')]:
                req = urllib.request.Request(f'http://127.0.0.1:{server.server_port}/v1/chat/completions', data=json.dumps({'messages': [{'role': 'user', 'content': 'BENCH_READ'}, {'role': 'tool', 'content': content}]}).encode(), headers={'Content-Type': 'application/json'})
                with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=2) as reply:
                    wire = reply.read().decode()
                self.assertIn(expected, wire)
            self.assertEqual([v['tool_result'] for v in server.calls], [True, True])
        finally:
            server.shutdown()
            server.server_close()
