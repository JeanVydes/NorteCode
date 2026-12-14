#!/usr/bin/env python3
"""Real private RUN_COMMAND; the only provider is our local fixed two-text witness."""
import json
import re
import secrets
import shutil
import sys
import threading
import time
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from bookmark import ActionError, Replay, SignedRuntime, controller, digest, save

OWNER = 'fixture-recipe'
SYSTEM = 'Only return the fixed receipt.'
HOLD = 'Fixed holder.'
NEXT = 'Fixed next.'

class Witness(Replay):
    def __init__(self):
        self.held = threading.Event()
        self.allow = threading.Event()
        self.second = threading.Event()
        self.effects = []
        super().__init__()

    def select_reply(self, payload, user, last):
        assert not payload.get('tools'), 'recipe was offered tools'
        assert [(m['role'],m['content']) for m in payload['messages']] == [('system',SYSTEM),('user',user)]
        assert user in (HOLD, NEXT)
        self.effects.append(user)
        if user == HOLD:
            self.held.set()
            assert self.allow.wait(12), 'timed out holding the first provider call'
        else:
            self.second.set()
        return {'content':'receipt'},'stop'

def run(binary, plugin, cancel):
    with TemporaryDirectory(prefix='nc-fixed-') as d, ExitStack() as cleanup:
        root = Path(d)
        witness = Witness()
        cleanup.callback(witness.server_close)
        cleanup.callback(witness.shutdown)
        rt = SignedRuntime(str(binary),root,'sqlite',witness,'unused.txt','unused')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        rt.sample_action = lambda *args: None
        directory = root/'plugins'
        directory.mkdir()
        shutil.copyfile(plugin,directory/(OWNER+plugin.suffix))
        rt.env['NORTE_CODE_PLUGINS'] = str(directory)
        service = rt.config/'service.json'
        cfg = json.loads(service.read_text())
        cfg['plugin_composition'] = {'bundled':[]}
        parent = cfg['agents'][0]
        parent.update(delegates=['fixed-child'],plugins={OWNER:{'capabilities':['supervise_jobs']}})
        cfg['raep_limits'] = {'max_concurrent_subagents_global':1}
        cfg['agents'].append(dict(id='fixed-child',name='Fixed child',default_provider='fixture',default_model='replayed',system_prompt=SYSTEM,skills={'enabled':False},compaction={'enabled':False},retry={'max_attempts':1}))
        cfg['fixed_recipes'] = {k:dict(owner=OWNER,parent=parent['id'],profile='fixed-child',provider='fixture',model='replayed',system=SYSTEM,task=task) for k, task in [('holder',HOLD),('next',NEXT),('alias',NEXT)]}
        save(service,cfg)
        cleanup.callback(rt.stop)
        cleanup.callback(witness.allow.set)
        rt.start()
        sid = rt.api('sessions',{'agent_id':parent['id'],'title':'fixed work admission'})['session_id']
        def run_action(action, recipe):
            return action.action(recipe,recipe+'-key',name=OWNER)
        def until(action, recipe, expected):
            stop = time.monotonic()+8
            while time.monotonic()<stop:
                result=run_action(action,recipe)
                if result in (expected if isinstance(expected,tuple) else (expected,)):
                    return
                time.sleep(.05)
            raise AssertionError((result,expected))
        with controller(rt,sid) as a:
            assert run_action(a,'holder') == 'Queued'
            assert witness.held.wait(6), 'first work failed before local HTTP'
            assert run_action(a,'next') == 'Queued'
            assert run_action(a,'next') == 'RecordedWaiting'
            try:
                duplicate = a.action('alias','next-key',name=OWNER)
            except ActionError:
                pass
            else:
                raise AssertionError(('same content does not identify same recipe',duplicate))
            assert run_action(a,'next') == 'RecordedWaiting'
            assert witness.effects == [HOLD]
            if not cancel:
                witness.allow.set()
                assert witness.second.wait(8), 'no automatic dispatch after capacity release'
                until(a,'next','Settled(Completed)')
        if cancel:
            # Causally wait for durable cancellation BEFORE releasing capacity.
            with controller(rt,sid) as a:
                until(a,'next','Settled(Killed)')
                witness.allow.set()
                # Already admitted HTTP may finish or be interrupted; neither refunds the send.
                until(a,'holder',('Settled(Completed)','Settled(Killed)','Settled(Failed)'))
        assert witness.effects == ([HOLD] if cancel else [HOLD,NEXT]), witness.effects
        return {'disconnected':cancel,'provider_requests':len(witness.effects)}

def reject_stale(binary, markers):
    with TemporaryDirectory(prefix='nc-fixed-abi-') as d, ExitStack() as cleanup:
        root = Path(d)
        witness = Witness()
        cleanup.callback(witness.server_close)
        cleanup.callback(witness.shutdown)
        rt = SignedRuntime(str(binary),root,'sqlite',witness,'unused.txt','unused')
        rt.env['NORTE_CODE_AUTH_TOKEN'] = secrets.token_urlsafe(32)
        directory = root/'plugins'
        directory.mkdir()
        for version, library in markers.items():
            shutil.copyfile(library, directory/f"old{version}{library.suffix}")
        rt.env["NORTE_CODE_PLUGINS"] = str(directory)
        cleanup.callback(rt.stop)
        rt.start()
        # Each marker exports a version but no factory. Looking up the factory first
        # would produce a missing-symbol error instead of this precise rejection.
        rows = rt.cli("service", "plugins", "--live", "list").splitlines()
        hosts = set()
        for version in markers:
            row, = [line for line in rows if line.startswith(f"old{version}:")]
            match = re.fullmatch(
                rf"old{version}: enabled \(was built against plugin interface {version}, host speaks ([0-9]+)\)",
                row,
            )
            assert match, row
            hosts.add(int(match[1]))
        host, = hosts
        assert host > max(markers), host
        assert not witness.effects
        return {"host": host, "rejected_before_factory": sorted(markers)}

if __name__=="__main__":
    binary, plugin, v14, v15 = [Path(p).resolve(strict=True) for p in sys.argv[1:]]
    print(json.dumps({"daemon": digest(binary), "plugin": digest(plugin),
                      "abi": reject_stale(binary, {14: v14, 15: v15}),
                      "runs": [run(binary, plugin, disconnect) for disconnect in (False, True)]}))
