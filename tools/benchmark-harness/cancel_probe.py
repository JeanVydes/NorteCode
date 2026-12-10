#!/usr/bin/env python3
"""Distinguish acknowledgment, wire terminal state, and actual admission of a later turn."""
import argparse, json, tempfile, threading, time, uuid
from pathlib import Path
from replay import Replay
from runtime import Runtime, save
from run import digest

def probe(rt, replay, prompt):
    session=rt.api('sessions', {'agent_id':'norte-code','title':'cancel-trace'})['session_id']
    original,follow=str(uuid.uuid4()),str(uuid.uuid4())
    replay.waiting.clear();replay.release.clear()
    result={'session_id':session,'original_turn':original,'followup_turn':follow,'provider_pause':prompt,'events':[]}
    try:
        with rt.controller(session) as (identity,s):
            clock=time.monotonic()
            ms=lambda:round(1000*(time.monotonic()-clock),3)
            def events():
                try:
                    while len(result['events'])<300:
                        line=s.readline()
                        if not line:break
                        if line.startswith(b'data:'):
                            event=json.loads(line[5:]); payload=event.get('payload',{})
                            if event['type'] in ('TURN_STATE_CHANGED','USER_INPUT_ACCEPTED','TOKEN_DELTA'):
                                result['events'].append({'ms':ms(),'type':event['type'],'turn_id':event.get('turn_id'),'state':payload.get('state'),'reason':payload.get('stop_reason')})
                except (TimeoutError, OSError, ValueError):pass
            listener=threading.Thread(target=events,daemon=True);listener.start()
            result['input_accepted']=rt.command(session,'USER_INPUT',{'prompt':prompt,'queue_policy':'reject'},identity,original).get('accepted')
            if not replay.waiting.wait(5):raise RuntimeError('no provider call')
            result['provider_observed_at_ms']=ms()
            result['cancel_accepted']=rt.command(session,'CANCEL_TURN',{},identity,original).get('accepted')
            result['cancel_ack_at_ms']=ms()
            time.sleep(3)
            try:
                result['followup_accepted']=rt.command(session,'USER_INPUT',{'prompt':'BENCH_FOLLOW','queue_policy':'reject'},identity,follow).get('accepted')
            except Exception as e:result['followup_error']=str(e)
            result['followup_ack_at_ms']=ms()
            time.sleep(1)
            replay.release.set();result['fixture_released_ms']=ms()
            listener.join(timeout=11)
    finally:replay.release.set()
    return result

def main():
    p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--out',type=Path,required=True);args=p.parse_args()
    if args.out.exists():p.error('output exists')
    replay=Replay()
    try:
        with tempfile.TemporaryDirectory(prefix='norte-cancel-') as tmp:
            rt=Runtime(str(args.binary.resolve()),Path(tmp),'sqlite',replay,'fixture.txt','unused')
            try:
                rt.start()
                save(args.out,{'binary_sha256':digest(args.binary),'traces':[probe(rt,replay,v) for v in ('BENCH_WAIT_HEADERS','BENCH_WAIT_STREAM')]})
            finally:rt.stop()
    finally:replay.shutdown();replay.server_close()
if __name__=='__main__':main()
