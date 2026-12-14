"""Normal observer stream, replay and history assertions for the signed local approval fixture."""
import json
import time
import urllib.request
import uuid


class Viewer:
    def __init__(self, runtime):
        self.base = runtime.base + "/raep/v1/sessions"
        self.identity = str(uuid.uuid4())
        self.headers = {"authorization": "Bearer local-test-only", "x-norte-client-id": self.identity}
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        self.session = None
        self.live = None

    def fetch(self, url, body=None, accept="application/json"):
        return self.opener.open(urllib.request.Request(url,
            data=None if body is None else json.dumps(body).encode(),
            headers=dict(self.headers, accept=accept, **{"content-type":"application/json"})), timeout=8)

    def attach(self):
        with self.fetch(self.base) as listing:
            sessions=json.load(listing)["sessions"]
        assert len(sessions)==1, "isolated test must have one persisted session"
        self.session = sessions[0]["session_id"]
        self.live = self.stream()

    def stream(self):
        url=(self.base+"/"+self.session+"/events?agent_id=norte-code&mode=observer"
             "&takeover=false&resume_from_seq=0&client_id="+self.identity)
        response=self.fetch(url,accept="text/event-stream")
        assert response.headers.get("x-norte-approval-controller") is None
        return response

    @staticmethod
    def metadata(stream):
        started=False
        deadline=time.monotonic()+8
        for line in stream:
            assert time.monotonic()<deadline, "missing tool lifecycle in observer stream"
            if not line.startswith(b"data:"): continue
            frame=json.loads(line[5:])
            body=frame["payload"]
            if frame["type"]=="TOOL_CALL_STARTED":
                assert body["tool_name"]=="read" and body["tool_call_id"]
                assert body.get("arguments") is None and body.get("source") is None
                started=True
            if frame["type"]=="TOKEN_DELTA" and "tool" in str(body.get("channel","")).lower():
                assert body.get("delta") == ""
            if frame["type"]=="TOOL_CALL_FINISHED" and started: return
        raise AssertionError("observer stream ended before projected tool metadata")

    def read_history(self, extra):
        payload={"limit":100,"include_rewound":False,**extra}
        frame={"version":"1.0","id":str(uuid.uuid4()),"session_id":self.session,
               "timestamp":0,"type":"HISTORY_GET","payload":payload}
        with self.fetch(self.base+"/"+self.session+"/commands",frame) as response:
            reply=json.load(response)
        rows=[row for answer in reply["events"] for row in answer["payload"].get("items",[])]
        calls=[row for row in rows if str(row.get("kind","")).lower()=="tool_call"]
        assert calls, "public history must preserve an identifiable tool call"
        for row in calls:
            assert "fixture-path-private-" not in json.dumps(row)
            assert "read" in json.dumps(row["content"])
        # Actual assistant text and tool outputs are not a protected argument channel.
        # Do not assert redaction of text the assistant independently chose to say.

    def verify(self):
        try:
            self.metadata(self.live)
        finally:
            self.live.close()
        with self.stream() as replay:
            self.metadata(replay)
            self.read_history({})
            self.read_history({"pagination":"items_v2"})

    def reopen(self, runtime):
        self.base = runtime.base + "/raep/v1/sessions"
        self.identity = str(uuid.uuid4())
        self.headers["x-norte-client-id"] = self.identity
        with self.stream():
            self.read_history({})
            self.read_history({"pagination":"items_v2"})
