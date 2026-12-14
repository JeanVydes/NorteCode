"""Offline contract tests: the named credential travels only to service startup."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/'tools/terminal-bench-adapter/harbor_norte_agent'))
sys.path.insert(0, str(ROOT/'tools/benchmark-harness'))
from catalogue import select_route
from runtime import Runtime


class RouteTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.providers = self.root/'providers.json'
        self.models = self.root/'models.json'
        entry = {'environment_keys': ['FIXTURE_KEY', 'EXTRA_KEY'],
                 'wires': [{'schema': 'openai', 'api': 'http://127.0.0.1:1/v1'}]}
        self.providers.write_text(json.dumps({'providers': {'one': entry, 'two': entry}}))
        self.models.write_text(json.dumps({'models': [{'provider_id': p, 'id': 'm'} for p in ('one','two')]}))

    def route(self, **kwargs):
        params = dict(providers_file=self.providers, models_file=self.models,
                      provider='one', model='m', key='FIXTURE_KEY',
                      environ={'FIXTURE_KEY':'dummy', 'EXTRA_KEY':'other'})
        return select_route(**(params|kwargs))

    def test_intersection(self):
        providers, models, env = self.route()
        self.assertEqual(set(providers['providers']), {'one'})
        self.assertEqual(providers['providers']['one']['environment_keys'], ['FIXTURE_KEY'])
        self.assertEqual(models['models'], [{'provider_id':'one','id':'m'}])
        self.assertEqual(env, {'FIXTURE_KEY':'dummy'})

    def test_missing_inputs(self):
        for bad in ({'model':'unlisted'}, {'provider':'unlisted'}, {'key':'UNKNOWN_KEY'},
                    {'key':'PATH'}, {'environ':{}}, {'providers_file':None}):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.route(**bad)

    def test_preflight_before_binary_or_output(self):
        out = self.root/'out'
        result = subprocess.run([sys.executable, '-B', str(Path(__file__).with_name('run.py')),
            '--out', str(out), '--binary', str(self.root/'no-binary'),
            '--providers-file', str(self.providers), '--models-file', str(self.models),
            '--provider','one','--model','m','--credential-env','FIXTURE_KEY'],
            capture_output=True, text=True, env={'PATH':os.defpath})
        self.assertEqual(result.returncode, 2)
        self.assertIn('missing credential environment variable', result.stderr)
        self.assertFalse(out.exists())

    def test_daemon_and_prompt_environments_are_separate(self):
        rt = Runtime('not-invoked', self.root, 'memory', type('Fixture', (), {'server_port':1}), 'fixture.txt', 'test')
        with patch('runtime.subprocess.Popen', side_effect=RuntimeError('probe')) as launch:
            with self.assertRaisesRegex(RuntimeError, 'probe'):
                rt.start(service_env=self.route()[2])
            rt.log.close()
            self.assertEqual(launch.call_args.kwargs['env']['FIXTURE_KEY'], 'dummy')
            self.assertNotIn('EXTRA_KEY', launch.call_args.kwargs['env'])
        self.assertNotIn('FIXTURE_KEY', rt.env)
        self.assertFalse((rt.config/'secrets.json').exists())


if __name__ == '__main__':
    unittest.main()
