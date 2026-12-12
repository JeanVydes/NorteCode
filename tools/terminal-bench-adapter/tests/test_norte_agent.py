"""Tests for the Norte Harbor adapter."""

import asyncio
import tempfile
import json
import unittest
from pathlib import Path
from unittest import mock

from harbor_norte_agent.config import SyntheticConfig
from harbor_norte_agent.norte import NorteAgent, NorteOptions
from harbor_norte_agent.transcript import parse_transcript

TRANSCRIPT = "\n".join(
    [
        '{"arguments":{"detach":false,"script":"ls -A"},"call_id":"call-1",'
        '"kind":"tool_call","tool":"shell"}',
        '{"call_id":"call-1","detached":false,"error":null,"is_error":false,'
        '"kind":"tool_result","output":"a\\nb","tool":"shell","truncated":false}',
        '{"kind":"text","text":"done","text_kind":"assistant"}',
    ]
)


class ParseTranscriptTest(unittest.TestCase):
    def test_tool_call_is_paired_with_its_result(self):
        trajectory = parse_transcript(TRANSCRIPT)

        self.assertEqual(trajectory.agent.name, "norte")
        call_step = trajectory.steps[0]
        self.assertEqual(call_step.source, "agent")
        self.assertIsNotNone(call_step.tool_calls)
        tool_call = call_step.tool_calls[0]
        self.assertEqual(tool_call.tool_call_id, "call-1")
        self.assertEqual(tool_call.function_name, "shell")
        self.assertEqual(tool_call.arguments, {"detach": False, "script": "ls -A"})

        self.assertIsNotNone(call_step.observation)
        result = call_step.observation.results[0]
        self.assertEqual(result.source_call_id, "call-1")
        self.assertEqual(result.content, "a\nb")
        self.assertIsNone(result.extra)

    def test_final_text_becomes_a_step(self):
        trajectory = parse_transcript(TRANSCRIPT)

        text_step = trajectory.steps[-1]
        self.assertEqual(text_step.message, "done")
        self.assertIsNone(text_step.tool_calls)

    def test_step_ids_are_sequential(self):
        trajectory = parse_transcript(TRANSCRIPT)

        self.assertEqual(
            [step.step_id for step in trajectory.steps],
            list(range(1, len(trajectory.steps) + 1)),
        )

    def test_no_metrics_are_invented(self):
        trajectory = parse_transcript(TRANSCRIPT)

        for step in trajectory.steps:
            self.assertIsNone(step.metrics)
        self.assertIsNone(trajectory.final_metrics.total_prompt_tokens)
        self.assertIsNone(trajectory.final_metrics.total_cost_usd)

    def test_non_json_lines_are_ignored(self):
        trajectory = parse_transcript("banner\n" + TRANSCRIPT + "\ntrailing noise")

        self.assertEqual(len(trajectory.steps), 2)

    def test_error_results_are_marked(self):
        text = (
            '{"call_id":"call-2","is_error":true,"kind":"tool_result",'
            '"output":"boom","tool":"shell"}\n'
            '{"kind":"text","text":"done","text_kind":"assistant"}'
        )

        trajectory = parse_transcript(text)

        orphan_step = trajectory.steps[-1]
        self.assertEqual(
            orphan_step.observation.results[0].extra, {"is_error": True}
        )

    def test_empty_transcript_raises(self):
        with self.assertRaises(ValueError):
            parse_transcript("only noise\n")


class NorteAgentTest(unittest.TestCase):
    def test_name(self):
        self.assertEqual(NorteAgent.name(), "norte")

    def _agent(self, **kwargs) -> NorteAgent:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        providers, models = documents()
        root = Path(tmp.name)
        for name, doc in [("providers.json", providers), ("models.json", models)]:
            (root/name).write_text(json.dumps(doc))
        patcher = mock.patch.dict("os.environ", {"FIXTURE_KEY": "dummy", "OTHER_KEY": "not-forwarded"}, clear=True)
        patcher.start()
        self.addCleanup(patcher.stop)
        return NorteAgent(provider="fixture", providers_file=str(root/"providers.json"),
                          models_file=str(root/"models.json"), credential_env="FIXTURE_KEY", logs_dir=Path("/tmp/logs"), model_name="fixture-model", **kwargs)

    def test_run_command_names_provider_and_model(self):
        agent = self._agent()
        command = agent._build_run_command(
            "fix it", NorteOptions(provider="fixture")
        )

        self.assertIn("norte -p 'fix it' --transcript --timeout 1800", command)
        self.assertIn("--provider fixture", command)
        self.assertIn("--model fixture-model", command)

    def test_run_command_has_no_provider_or_model_when_none_is_given(self):
        agent = NorteAgent(logs_dir=Path("/tmp/logs"))
        command = agent._build_run_command("hi", NorteOptions())

        self.assertNotIn("--provider", command)
        self.assertNotIn("--model", command)

    def test_instruction_is_quoted(self):
        agent = self._agent()
        command = agent._build_run_command("hi; rm -rf /", NorteOptions())

        self.assertIn("'hi; rm -rf /'", command)

    def test_prompt_gets_no_credentials(self):
        agent = self._agent()
        environment = mock.AsyncMock()
        environment.exec.return_value = mock.Mock(
            return_code=0, stdout="", stderr=""
        )

        asyncio.run(agent.run("hi", environment, mock.Mock()))

        _, kwargs = environment.exec.call_args
        self.assertFalse(kwargs.get("env"))


    def test_install_builds_norte_when_no_binary_is_given(self):
        agent = self._agent()
        environment = mock.AsyncMock()
        environment.exec.return_value = mock.Mock(return_code=0, stdout="", stderr="")

        asyncio.run(agent.install(environment))

        commands = [call.kwargs["command"] for call in environment.exec.call_args_list]
        install = [c for c in commands if "cargo install" in c]
        self.assertEqual(len(install), 1)
        self.assertIn("--git https://github.com/JeanVydes/NorteCode", install[0])
        self.assertIn("--branch main norte-code-cli", install[0])

    def test_install_skips_cargo_when_a_binary_is_given(self):
        agent = self._agent(binary="/tmp/norte")
        environment = mock.AsyncMock()
        environment.exec.return_value = mock.Mock(return_code=0, stdout="", stderr="")

        asyncio.run(agent.install(environment))

        commands = [call.kwargs["command"] for call in environment.exec.call_args_list]
        self.assertFalse(any("cargo install" in c for c in commands))


    def test_configuration_only_exports_key_to_daemon(self):
        agent = self._agent()
        environment = mock.AsyncMock()
        environment.exec.return_value = mock.Mock(return_code=0, stdout="", stderr="")
        with mock.patch.object(agent, "_upload_config_text", new_callable=mock.AsyncMock) as upload:
            asyncio.run(agent.configure(environment))
        self.assertEqual({call.kwargs["filename"] for call in upload.await_args_list},
                         {"providers.json", "models.json", "service.json"})
        calls = [call.kwargs for call in environment.exec.call_args_list]
        self.assertEqual([c["env"] for c in calls if c.get("env")], [{"FIXTURE_KEY": "dummy"}])
        self.assertIn("service up", calls[-1]["command"])

    def test_reject_harbor_ambient_env_before_install(self):
        agent = self._agent(extra_env={"OTHER_KEY": "not-forwarded"})
        environment = mock.AsyncMock()
        with self.assertRaises(ValueError):
            asyncio.run(agent.install(environment))
        environment.exec.assert_not_awaited()


def documents():
    return ({"providers": {"fixture": {"wires": [{"api": "http://127.0.0.1:1/v1", "schema": "openai"}],
                                      "environment_keys": ["FIXTURE_KEY"]}}},
            {"models": [{"id": "fixture-model", "provider_id": "fixture"}]})


class SyntheticConfigTest(unittest.TestCase):
    def test_files_are_json_documents(self):
        files = SyntheticConfig(*documents()).files()

        self.assertEqual(
            set(files), {"providers.json", "models.json", "service.json"}
        )
        for body in files.values():
            json.loads(body)

    def test_agent_has_only_the_shell_tool_and_no_model(self):
        service = json.loads(SyntheticConfig(*documents()).files()["service.json"])
        agent = service["agents"][0]

        self.assertEqual(agent["tools"]["enabled"], ["shell"])
        self.assertEqual(agent["tools"]["disabled"], [])
        self.assertIsNone(agent["default_model"])
        self.assertIsNone(agent["default_provider"])

    def test_catalogue_holds_fixture(self):
        files = SyntheticConfig(*documents()).files()
        providers = json.loads(files["providers.json"])["providers"]
        models = json.loads(files["models.json"])["models"]

        self.assertEqual(providers["fixture"]["environment_keys"], ["FIXTURE_KEY"])
        self.assertTrue(all(model["provider_id"] == "fixture" for model in models))


if __name__ == "__main__":
    unittest.main()
