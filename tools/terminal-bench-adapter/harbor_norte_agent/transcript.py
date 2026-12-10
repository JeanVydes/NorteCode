"""Parse Norte's ``--transcript`` JSONL into an ATIF trajectory.

The transcript is printed one JSON object per line (see ``norte -p ... --transcript``).
Lines that are not JSON objects -- CLI banners, stderr noise merged by ``tee`` --
are ignored so a partially written log still yields a usable trajectory.
"""

import json
from typing import Any

from harbor.models.trajectories import (
    Agent,
    FinalMetrics,
    Observation,
    ObservationResult,
    Step,
    ToolCall,
    Trajectory,
)

_KIND_TOOL_CALL = "tool_call"
_KIND_TOOL_RESULT = "tool_result"
_KIND_TEXT = "text"


def parse_transcript(
    text: str,
    *,
    agent_version: str = "unknown",
    model_name: str | None = None,
    session_id: str | None = None,
) -> Trajectory:
    """Build a Trajectory from the JSONL transcript.

    Raises:
        ValueError: when the text holds no transcript item at all.
    """
    items = list(_transcript_items(text))
    if not items:
        raise ValueError("no transcript items found")

    results = _results_by_call_id(items)
    steps: list[Step] = []
    seen_call_ids: set[str] = set()

    for item in items:
        kind = item.get("kind")
        if kind == _KIND_TOOL_CALL:
            steps.append(_tool_call_step(item, results, seen_call_ids, len(steps) + 1))
        elif kind == _KIND_TEXT:
            message = str(item.get("text") or "")
            if message:
                steps.append(
                    Step(
                        step_id=len(steps) + 1,
                        source="agent",
                        message=message,
                    )
                )

    for call_id, result in results.items():
        if call_id in seen_call_ids:
            continue
        steps.append(_orphan_result_step(result, len(steps) + 1))

    if not steps:
        raise ValueError("transcript has no text or tool call items")

    return Trajectory(
        session_id=session_id,
        agent=Agent(name="norte", version=agent_version, model_name=model_name),
        steps=steps,
        final_metrics=FinalMetrics(total_steps=len(steps)),
    )


def _transcript_items(text: str) -> list[dict[str, Any]]:
    items: list[dict[str, Any]] = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            payload = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(payload, dict):
            items.append(payload)
    return items


def _results_by_call_id(items: list[dict[str, Any]]) -> dict[str, dict[str, Any]]:
    results: dict[str, dict[str, Any]] = {}
    for item in items:
        if item.get("kind") != _KIND_TOOL_RESULT:
            continue
        call_id = item.get("call_id")
        if isinstance(call_id, str):
            results[call_id] = item
    return results


def _tool_call_step(
    item: dict[str, Any],
    results: dict[str, dict[str, Any]],
    seen_call_ids: set[str],
    step_id: int,
) -> Step:
    call_id = item.get("call_id")
    if not isinstance(call_id, str) or not call_id:
        call_id = f"call-{step_id}"
    seen_call_ids.add(call_id)
    arguments = item.get("arguments")
    tool_call = ToolCall(
        tool_call_id=call_id,
        function_name=str(item.get("tool") or "unknown"),
        arguments=arguments if isinstance(arguments, dict) else {},
    )
    result = results.get(call_id)
    return Step(
        step_id=step_id,
        source="agent",
        message="",
        tool_calls=[tool_call],
        observation=_observation(result) if result is not None else None,
    )


def _orphan_result_step(result: dict[str, Any], step_id: int) -> Step:
    return Step(
        step_id=step_id,
        source="agent",
        message="",
        observation=Observation(
            results=[
                ObservationResult(
                    source_call_id=None,
                    content=str(result.get("output") or ""),
                    extra=_result_extra(result),
                )
            ]
        ),
    )


def _observation(result: dict[str, Any]) -> Observation:
    call_id = result.get("call_id")
    return Observation(
        results=[
            ObservationResult(
                source_call_id=call_id if isinstance(call_id, str) else None,
                content=str(result.get("output") or ""),
                extra=_result_extra(result),
            )
        ]
    )


def _result_extra(result: dict[str, Any]) -> dict[str, Any] | None:
    return {"is_error": True} if result.get("is_error") else None
