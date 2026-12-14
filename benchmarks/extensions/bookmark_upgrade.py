#!/usr/bin/env python3
"""Same-owner bookmark schema upgrade across daemon restarts. No plugin gets raw store access."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import re
import secrets
import shutil
from tempfile import TemporaryDirectory

from bookmark import (ActionError, GRANTS, NAME, Replay, SignedRuntime, digest, original_items,
                      registered_commands, save)
from context_projection import sequential_controller

V2='bookmark-upgrade'

def run(binary,first,upgrade,backend):
    hashes=[digest(p) for p in (binary,first,upgrade,Path(__file__))]
    assert hashes[1]!=hashes[2], 'both versions resolve to one artifact'
    with TemporaryDirectory(prefix='norte-state-upgrade-') as work, ExitStack() as cleanup:
        folder=Path(work)
        provider=Replay();cleanup.callback(provider.server_close);cleanup.callback(provider.shutdown)
        rt=SignedRuntime(str(binary),folder,backend,provider,'fixture.txt','unused')
        rt.env['NORTE_CODE_AUTH_TOKEN']=secrets.token_urlsafe(32)
        rt.sample_action=lambda *_:None
        plugins=folder/'plugins';plugins.mkdir();rt.env['NORTE_CODE_PLUGINS']=str(plugins)
        slot=plugins/(NAME+first.suffix)
        cfg_path=rt.config/'service.json';cfg=json.loads(cfg_path.read_text())
        cleanup.callback(rt.stop)
        def start(artifact,caps):
            rt.stop()
            if artifact:
                shutil.copyfile(artifact,slot)
                assert digest(slot)==digest(artifact)
            else: slot.unlink(missing_ok=True)
            cfg['plugin_composition']={'bundled':[], 'strategies':{'tool.bookmark_read':NAME} if artifact==first else {}}
            cfg['agents'][0]['plugins']={NAME:{'capabilities':caps}} if artifact else {}
            save(cfg_path,cfg);rt.start()
        def new():
            return rt.api('sessions',{'agent_id':'norte-code','title':'schema acceptance'})['session_id']
        start(first,GRANTS)
        sid=new()
        for prompt in ('source turn','settle the previous turn'):
            assert rt.cli('--session-id',sid,'--timeout','12','-p',prompt)=='bench-ok'
        with sequential_controller(rt,sid) as c:
            before=original_items(rt,c)
            saved=c.action('save','0')
            match=re.fullmatch(r'bookmark revision=1 sequence=(\d+) item=(.+)',saved)
            assert match and match[2] in {r.get('id') for r in before},'source not in canonical history'
            expected=f'v2 revision=2 sequence={match[1]} item={match[2]}'
            assert c.action('get')==saved
        start(None,[])
        assert NAME not in registered_commands(rt)
        with sequential_controller(rt,sid) as c: assert original_items(rt,c)==before
        start(upgrade,['read_state'])
        assert V2 in registered_commands(rt) and NAME not in registered_commands(rt)
        with sequential_controller(rt,sid) as c:
            assert c.action('get',name=V2)=='upgrade required revision=1'
            try: c.action('upgrade',name=V2)
            except ActionError as ex: assert str(ex)=='403',ex
            else: raise AssertionError('CAS succeeded without write_state')
        start(upgrade,['read_state','write_state'])
        with sequential_controller(rt,sid) as c:
            assert original_items(rt,c)==before
            assert c.action('get',name=V2)=='upgrade required revision=1','denied CAS mutated state'
            assert c.action('upgrade',name=V2)==expected
            assert c.action('upgrade',name=V2)==expected,'already migrated state was written again'
        future=new()
        with sequential_controller(rt,future) as c:
            assert c.action('seed-future-control',name=V2)=='seeded fixture revision=1'
            assert c.action('get',name=V2)=='unsupported schema=3 revision=1'
            try: c.action('upgrade',name=V2)
            except ActionError as ex: assert str(ex)=='503',ex # host maps ExtensionError::Invalid to Service/503
            else: raise AssertionError('upgrade claimed success on unknown schema')
            assert c.action('inspect-future-control',name=V2)=='future fixture intact revision=1'
        start(upgrade,['read_state','write_state'])
        with sequential_controller(rt,future) as c:
            assert c.action('inspect-future-control',name=V2)=='future fixture intact revision=1'
        with sequential_controller(rt,sid) as c:
            assert c.action('get',name=V2)==expected
            assert original_items(rt,c)==before
        assert len(provider.calls)==2
        assert hashes==[digest(p) for p in (binary,first,upgrade,Path(__file__))]
        print(json.dumps(dict(backend=backend,cli_sha256=hashes[0],v1_sha256=hashes[1],v2_sha256=hashes[2],
          driver_sha256=hashes[3],canonical_rows=len(before),same_item_id=match[2],same_sequence=int(match[1]),
          cas_revision_transition=[1,2],repeat_did_not_write=True,read_only_migration_denied=403,
          future_upgrade_refused_http=503,future_schema_preserved_after_reopen=True,provider_requests=2)))

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for option in ('binary','v1','v2'): parser.add_argument('--'+option,type=Path,required=True)
    parser.add_argument('--backend',choices=['sqlite','jsonl'],default='sqlite')
    a=parser.parse_args()
    run(*(p.resolve(strict=True) for p in (a.binary,a.v1,a.v2)),a.backend)
