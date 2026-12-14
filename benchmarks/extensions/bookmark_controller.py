#!/usr/bin/env python3
"""Real controller approval lease across takeover with the same client label."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import secrets
import shutil
from tempfile import TemporaryDirectory
import uuid

from bookmark import ActionError, BookmarkReplay, GRANTS, NAME, SignedRuntime, controller, digest, save


def expect_denied(session):
    try:
        session.action('get')
    except ActionError as exc:
        assert str(exc) == '403', exc
    else:
        raise AssertionError('a retired controller still admitted a private read')


def run(binary, library):
    with TemporaryDirectory(prefix='norte-bookmark-controller-') as work, ExitStack() as cleanup:
        root = Path(work)
        replay = BookmarkReplay()
        cleanup.callback(replay.server_close)
        cleanup.callback(replay.shutdown)
        rt = SignedRuntime(str(binary), root, 'sqlite', replay, 'fixture.txt', 'unused')
        cleanup.callback(rt.stop)
        rt.sample_action = lambda *_: None
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        plugins = root / 'plugins'
        plugins.mkdir()
        shutil.copyfile(library, plugins / (NAME + library.suffix))
        rt.env['NORTE_CODE_PLUGINS'] = str(plugins)
        cfg_path = rt.config / 'service.json'
        cfg = json.loads(cfg_path.read_text())
        cfg['plugin_composition'] = {'bundled': []}
        cfg['agents'][0]['plugins'] = {NAME: {'capabilities': GRANTS}}
        save(cfg_path, cfg)
        rt.start()

        sid = rt.api('sessions', {'agent_id': 'norte-code', 'title': 'controller isolation'})['session_id']
        client = str(uuid.uuid4())
        expected = 'bookmark revision=0 absent'
        with controller(rt, sid, client=client, takeover=True) as first:
            assert first.action('get') == expected
            with controller(rt, sid, client=client, takeover=True) as second:
                assert first.proof != second.proof
                expect_denied(first)
                assert second.action('get') == expected
        with controller(rt, sid, client=client, takeover=True) as third:
            expect_denied(second)
            assert third.action('get') == expected
        assert not replay.calls
        print(json.dumps(dict(binary_sha256=digest(binary), plugin_sha256=digest(library),
                              same_client_label=True, unauthorized_after_takeover=403,
                              unauthorized_after_reattach=403, provider_requests=0)))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--fixture', type=Path, required=True)
    args = parser.parse_args()
    run(args.binary.resolve(strict=True), args.fixture.resolve(strict=True))
