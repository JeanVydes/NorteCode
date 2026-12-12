#!/usr/bin/env python3
"""Check the serialized SQLite node limit through the CLI and RAEP (loopback only)."""
import argparse
from contextlib import closing, ExitStack
import hashlib
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import uuid

from terminal import Replay, Runtime, digest
from slow_observer import frames

NODE_LIMIT = 1_048_576
TERMINAL_STATES = frozenset({'COMPLETED', 'FAILED', 'CANCELLED', 'STOPPED'})


class BoundaryReply(Replay):
    def __init__(self, size):
        self.size = size
        super().__init__()

    def select_reply(self, payload, user, last):
        return {'content': 'x' * self.size}, 'stop'


def run_turn(rt, session, size):
    with rt.controller(session) as (client, stream):
        turn = str(uuid.uuid4())
        reply = rt.command(session, 'USER_INPUT', {
            'prompt': 'single-node control', 'queue_policy': 'reject',
        }, client, turn)
        if not reply.get('accepted'):
            raise RuntimeError('fixture turn was not accepted')
        received, seen = 0, hashlib.sha256()
        for event in frames(stream, session):
            if event.get('turn_id') != turn:
                continue
            payload = event['payload']
            if event['type'] == 'TOKEN_DELTA' and payload.get('channel', '').lower() == 'text':
                data = payload['delta'].encode()
                received += len(data)
                seen.update(data)
            if event['type'] == 'TURN_STATE_CHANGED' and payload['state'] in TERMINAL_STATES:
                if received != size or seen.digest() != hashlib.sha256(b'x' * size).digest():
                    raise RuntimeError(f'wrong streamed content: wanted {size}, received {received} bytes')
                return payload
    raise RuntimeError('missing terminal correlated to fixture turn')


def sample(binary, size):
    with TemporaryDirectory(prefix='norte-node-limit-') as workspace, ExitStack() as stack:
        root = Path(workspace)
        provider = BoundaryReply(size)
        stack.callback(provider.server_close)
        stack.callback(provider.shutdown)
        rt = Runtime(str(binary), root, 'sqlite', provider, 'fixture.txt', 'unused')
        stack.callback(rt.stop)
        rt.start()
        session = rt.api('sessions', {
            'agent_id': 'norte-code', 'title': 'single-node control',
        })['session_id']
        completed = run_turn(rt, session, size)
        rt.stop()
        database = root / 'store/norte-code/sessions.db'
        with closing(sqlite3.connect(database.as_uri() + '?mode=ro', uri=True)) as db:
            sizes = [length for length, in db.execute(
                'SELECT length(CAST(data AS BLOB)) FROM nodes ORDER BY 1'
            )]
        if len(provider.calls) != 1:
            raise RuntimeError('the fixture provider was called more or less than once')
        return {
            'payload_bytes': size,
            'state': completed['state'],
            'error': (completed.get('error') or {}).get('code'),
            'persisted_node_lengths': sizes,
            'provider_calls': len(provider.calls),
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    # Identifiers and timestamps add a small amount of JSON. Bracket the
    # stored limit without depending on their precise serialization length.
    accepted = sample(binary, NODE_LIMIT - 4096)
    refused = sample(binary, NODE_LIMIT + 4096)
    if accepted['state'] != 'COMPLETED' or not (
        accepted['payload_bytes'] < max(accepted['persisted_node_lengths']) <= NODE_LIMIT
    ):
        raise RuntimeError(f'valid large node was not persisted: {accepted}')
    if refused['state'] != 'FAILED' or refused['error'] != 'internal':
        raise RuntimeError(f'local persistence fault misclassified: {refused}')
    if (len(refused['persisted_node_lengths']) + 1 != len(accepted['persisted_node_lengths'])
            or max(refused['persisted_node_lengths']) >= 8192):
        raise RuntimeError(f'refused assistant node changed the graph: {refused}')
    print(json.dumps({'binary_sha256': digest(binary), 'accepted': accepted, 'refused': refused}))


if __name__ == '__main__':
    main()
