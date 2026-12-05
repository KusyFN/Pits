"""End-to-end standalone request against a real pinnad process (ADR 0017).

pinnad starts in standalone mode with its three services on a fake
OpenAI-compatible server that this test runs. The microphone is a WAV made
from the wake word fixture's first "Alexa" and a tone standing in for the
request, so the energy VAD hears speech and its end. The request then runs:

  wake word -> end of speech -> POST /audio/transcriptions
  -> POST /chat/completions (the brain calls set_timer)
  -> POST /chat/completions (the brain answers)
  -> POST /audio/speech -> the reply plays -> back to idle.

A second test asks the brain to remember something (ADR 0042): the brain
calls save_note, and the next request's system prompt carries the note.

A third works with the owner's calendar on a fake CalDAV server (ADR 0044):
the brain reads it, adds an event and removes it again.

A fourth sets a reminder (ADR 0047): the words are recorded in the
satellite's voice before the tool answers, and kept with the reminder.

Home Assistant's client sees no voice assistant features.

Run: just e2e   (needs `just models`)
"""

import array
import asyncio
import http.client
import http.server
import io
import json
import math
import struct
import threading
import time
import urllib.error
import wave
from datetime import datetime, timedelta
from pathlib import Path
from zoneinfo import ZoneInfo

from aioesphomeapi import APIClient

from test_voice_flow import FIXTURE, free_port, rpc, start_pinnad

KEY = "sk-e2e-0123456789abcdef"
TRANSCRIPT = "set a tea timer for one minute"
ANSWER = "Your tea timer runs for one minute."
REMEMBER = "Remember that my key is in the blue pot."
SAVED = "Saved to the notes for everyone."
SET_TIMER = {
    "index": 0,
    "id": "call_1",
    "type": "function",
    "function": {"name": "set_timer", "arguments": '{"seconds": 60, "name": "tea"}'},
}
SAVE_NOTE = {
    "index": 0,
    "id": "call_1",
    "type": "function",
    "function": {
        "name": "save_note",
        "arguments": json.dumps({"text": "my key is in the blue pot", "for": "everyone"}),
    },
}


def request_wav(dst: Path, lead: float = 0.0):
    """`lead` seconds of silence, the fixture's first wake word, then a 1.5 s
    tone and silence."""
    with wave.open(str(FIXTURE)) as w:
        params = w.getparams()
        rate = w.getframerate()
        head = w.readframes(int(3.2 * rate))
    tone = array.array(
        "h", (int(9000 * math.sin(2 * math.pi * 300 * i / rate)) for i in range(int(1.5 * rate)))
    )
    silence = bytes(2 * int(0.3 * rate))
    with wave.open(str(dst), "wb") as w:
        w.setparams(params)
        w.writeframes(bytes(2 * int(lead * rate)) + head + silence + tone.tobytes() + bytes(2 * 4 * rate))


def reply_wav() -> bytes:
    """Half a second of quiet audio as the spoken reply."""
    out = io.BytesIO()
    with wave.open(out, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(16000)
        w.writeframes(bytes(2 * 8000))
    return out.getvalue()


class Provider(http.server.ThreadingHTTPServer):
    """A fake OpenAI-compatible service that records what it was sent. Its
    chat rounds call `calls` in turn, or only `first_call`; the round after
    them answers `answer`."""

    def __init__(self, transcript=TRANSCRIPT, first_call=SET_TIMER, answer=ANSWER, calls=None):
        super().__init__(("127.0.0.1", 0), ProviderHandler)
        self.requests: list[dict] = []
        self.chats = 0
        self.lock = threading.Lock()
        self.transcript = transcript
        self.calls = calls if calls is not None else [first_call]
        self.answer = answer


class ProviderHandler(http.server.BaseHTTPRequestHandler):
    server: Provider

    def log_message(self, *args):
        pass

    def record(self, body: bytes):
        with self.server.lock:
            self.server.requests.append(
                {
                    "method": self.command,
                    "path": self.path,
                    "auth": self.headers.get("Authorization"),
                    "type": self.headers.get("Content-Type", ""),
                    "body": body,
                }
            )

    def reply(self, status: int, body: bytes, content_type: str):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.record(b"")
        models = {"data": [{"id": "whisper-1"}, {"id": "gpt-test"}]}
        self.reply(200, json.dumps(models).encode(), "application/json")

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        self.record(body)
        if self.path == "/v1/audio/transcriptions":
            text = self.server.transcript
            self.reply(200, json.dumps({"text": text}).encode(), "application/json")
        elif self.path == "/v1/chat/completions":
            with self.server.lock:
                self.server.chats += 1
                n = self.server.chats
                calls = self.server.calls
            if n <= len(calls):
                chunks = [{"choices": [{"delta": {"tool_calls": [calls[n - 1]]}}]}]
            else:
                chunks = [{"choices": [{"delta": {"content": self.server.answer}}]}]
            chunks.append({"choices": [], "usage": {"prompt_tokens": 120, "completion_tokens": 9}})
            sse = "".join(f"data: {json.dumps(c)}\n\n" for c in chunks) + "data: [DONE]\n\n"
            self.reply(200, sse.encode(), "text/event-stream")
        elif self.path == "/v1/audio/speech":
            self.reply(200, reply_wav(), "audio/wav")
        else:
            self.reply(404, b"", "text/plain")


def seed(settings_dir: Path, base_url: str):
    """Standalone mode with all three services checked on `base_url`."""
    (settings_dir / "standalone.toml").write_text(
        f"""follow_ups = false

[[connections]]
id = "custom-1"
preset = "custom"
base_url = "{base_url}"
revision = 1

[stt]
connection = "custom-1"
model = "whisper-1"
checked = 1

[chat]
connection = "custom-1"
model = "gpt-test"
checked = 1

[tts]
connection = "custom-1"
model = "nova"
checked = 1
"""
    )
    secrets = settings_dir / "secrets.toml"
    secrets.write_text(f'[connections.custom-1]\nurl = "{base_url}"\nkey = "{KEY}"\n')
    secrets.chmod(0o600)
    # Nobody is enrolled: every request runs as Everyone else, with its
    # extra instructions.
    (settings_dir / "people.toml").write_text(
        '[everyone_else]\ninstructions = "Answer like a pirate."\nrevision = 2\n'
    )


async def no_voice_for_home_assistant(port: int):
    client = APIClient("127.0.0.1", port, None)
    for _ in range(50):
        try:
            await client.connect(login=True)
            break
        except Exception:
            await asyncio.sleep(0.1)
    info = await client.device_info()
    await client.disconnect()
    return info.voice_assistant_feature_flags


def posted(provider: Provider) -> list[str]:
    with provider.lock:
        return [r["path"] for r in provider.requests if r["method"] == "POST"]


def wait_for(what: str, ok, timeout: float):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = ok()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError(f"timed out waiting for {what}")


def test_a_spoken_request_runs_on_the_owners_services(tmp_path):
    provider = Provider()
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    base_url = f"http://127.0.0.1:{provider.server_port}/v1"
    mic = tmp_path / "request.wav"
    request_wav(mic)
    api = free_port()
    runs = start_pinnad(
        settings='mode = "standalone"\n',
        extra=f'[api]\nlisten = "127.0.0.1:{api}"\n',
        fixture=mic,
        before_start=lambda settings_file: seed(settings_file.parent, base_url),
    )
    try:
        port, proc, settings_file = next(runs)
        assert asyncio.run(no_voice_for_home_assistant(port)) == 0

        def paths():
            with provider.lock:
                return [r["path"] for r in provider.requests if r["method"] == "POST"]

        wait_for("the reply", lambda: "/v1/audio/speech" in paths(), 25)
        status = wait_for(
            "idle",
            lambda: (s := rpc(api, "GetStatus", {})["status"]).get("phase") == "PHASE_IDLE" and s,
            10,
        )
        assert proc.poll() is None, "pinnad exited"

        assert paths() == [
            "/v1/audio/transcriptions",
            "/v1/chat/completions",
            "/v1/chat/completions",
            "/v1/audio/speech",
        ]
        with provider.lock:
            sent = list(provider.requests)
        assert all(r["auth"] == f"Bearer {KEY}" for r in sent), [r["auth"] for r in sent]

        upload = next(r for r in sent if r["path"] == "/v1/audio/transcriptions")
        assert upload["type"].startswith("multipart/form-data"), upload["type"]
        assert b"RIFF" in upload["body"] and b"whisper-1" in upload["body"]

        chats = [json.loads(r["body"]) for r in sent if r["path"] == "/v1/chat/completions"]
        assert chats[0]["model"] == "gpt-test" and chats[0]["stream"] is True
        assert chats[0]["messages"][-1] == {"role": "user", "content": TRANSCRIPT}
        assert any(t["function"]["name"] == "set_timer" for t in chats[0]["tools"])
        system = chats[0]["messages"][0]
        assert system["role"] == "system" and "Answer like a pirate." in system["content"]
        assert "The speaker is" not in system["content"]
        tool_result = chats[1]["messages"][-1]
        assert tool_result["role"] == "tool" and tool_result["tool_call_id"] == "call_1"

        speech = json.loads(next(r for r in sent if r["path"] == "/v1/audio/speech")["body"])
        assert speech["input"] == ANSWER and speech["voice"] == "nova"

        # The brain's tool call started a device timer.
        timers = status.get("timers", [])
        assert [t.get("name") for t in timers] == ["tea"], timers
        assert not status.get("assistant", {}).get("lastError"), status.get("assistant")

        # Neither the key nor what was said reaches the log at info level.
        log = (settings_file.parent / "pinnad.log").read_text()
        assert KEY not in log
        assert TRANSCRIPT not in log and ANSWER not in log
        assert "profile: Everyone else (no model)" in log
    finally:
        provider.shutdown()
        runs.close()


class Timeline:
    """`WatchTimeline` on the satellite's API: every message it sends, as the
    dashboard reads it."""

    def __init__(self, api: int):
        self.items: list[dict] = []
        self.lock = threading.Lock()
        self.conn = http.client.HTTPConnection("127.0.0.1", api, timeout=30)
        payload = b"{}"
        self.conn.request(
            "POST",
            "/pinna.v1.DeviceService/WatchTimeline",
            b"\0" + struct.pack(">I", len(payload)) + payload,
            {"Content-Type": "application/connect+json", "Connect-Protocol-Version": "1"},
        )
        self.res = self.conn.getresponse()
        assert self.res.status == 200, self.res.status
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        try:
            while True:
                head = self.res.read(5)
                if len(head) < 5:
                    return
                flags, size = head[0], struct.unpack(">I", head[1:])[0]
                payload = json.loads(self.res.read(size) or b"{}")
                if flags & 2:
                    return
                with self.lock:
                    self.items.append(payload)
        except (OSError, http.client.HTTPException):
            return

    def close(self):
        self.conn.close()

    def snapshot(self) -> list[dict]:
        with self.lock:
            return list(self.items)

    def events(self) -> list[dict]:
        return [e for i in self.snapshot() for e in i.get("batch", {}).get("events", [])]

    def requests(self) -> dict[str, dict]:
        """The last version of each request, by id."""
        out = {}
        for i in self.snapshot():
            for r in i.get("batch", {}).get("requests", []):
                out[r["id"]] = r
        return out


def start_debugging(api: int):
    # The API is still starting on the first calls.
    for _ in range(100):
        try:
            return rpc(api, "StartDebugging", {"minutes": 15})
        except (urllib.error.URLError, ConnectionError):
            time.sleep(0.1)
    raise AssertionError("StartDebugging never answered")


def test_a_request_with_debugging_on_leaves_its_timeline(tmp_path):
    provider = Provider()
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    base_url = f"http://127.0.0.1:{provider.server_port}/v1"
    mic = tmp_path / "request.wav"
    # Silence first, so debugging is on before the wake word is heard.
    request_wav(mic, lead=6.0)
    api = free_port()
    runs = start_pinnad(
        settings='mode = "standalone"\n',
        extra=f'[api]\nlisten = "127.0.0.1:{api}"\n',
        fixture=mic,
        before_start=lambda settings_file: seed(settings_file.parent, base_url),
    )
    timeline = None
    try:
        next(runs)
        start_debugging(api)
        timeline = Timeline(api)
        state = wait_for("the state", lambda: (timeline.snapshot() or [None])[0], 5)
        assert state["state"].get("on") is True, state

        def phases():
            return [e["detail"] for e in timeline.events() if e["kind"] == "TIMELINE_EVENT_KIND_PHASE"]

        wait_for("the request to end", lambda: phases()[-1:] == ["idle"] and len(phases()) >= 4, 40)
        requests = wait_for(
            "the requests",
            lambda: (r := timeline.requests())
            and sum(q.get("outcome") == "TIMELINE_OUTCOME_DONE" for q in r.values()) >= 4
            and r,
            10,
        )
        events = timeline.events()

        def of(kind: str) -> list[dict]:
            return [e for e in events if e["kind"] == f"TIMELINE_EVENT_KIND_{kind}"]

        assert any("alexa" in e["detail"].lower() for e in of("WAKE")), of("WAKE")
        assert phases() == ["listening", "thinking", "speaking", "idle"], phases()
        assert of("END_OF_SPEECH"), events
        stages = {e["detail"]: e for e in of("STAGE")}
        for name in ["speech-to-text", "model", "text-to-speech", "tool set_timer"]:
            assert name in stages, (name, list(stages))
        for stage in stages.values():
            assert int(stage["endUnixMs"]) >= int(stage["unixMs"]) > 0, stage

        ours = sorted(
            (r for r in requests.values() if "/v1/" in r["url"]), key=lambda r: int(r["startUnixMs"])
        )
        assert [(r["method"], r["url"].split("/v1")[1]) for r in ours] == [
            ("POST", "/audio/transcriptions"),
            ("POST", "/chat/completions"),
            ("POST", "/chat/completions"),
            ("POST", "/audio/speech"),
        ], ours
        for r in ours:
            assert r["outcome"] == "TIMELINE_OUTCOME_DONE" and r["status"] == 200, r
            assert int(r["firstBodyUnixMs"]) > 0 and int(r["endUnixMs"]) > 0, r

        # What was said reaches no field of the stream.
        everything = json.dumps(timeline.snapshot())
        assert TRANSCRIPT not in everything and ANSWER not in everything
        assert KEY not in everything
        assert all(not r.get("bodyOut") and not r.get("bodyIn") for r in requests.values())

        # Stopping clears it: the next follower sees it off and empty.
        rpc(api, "StopDebugging", {})
        timeline.close()
        timeline = Timeline(api)
        first = wait_for("the state", lambda: (timeline.snapshot() or [None])[0], 5)
        assert not first["state"].get("on"), first
        time.sleep(1)
        assert len(timeline.snapshot()) == 1, timeline.snapshot()
    finally:
        if timeline:
            timeline.close()
        provider.shutdown()
        runs.close()


def test_a_remembered_note_is_in_the_prompt_of_the_next_request(tmp_path):
    provider = Provider(transcript=REMEMBER, first_call=SAVE_NOTE, answer=SAVED)
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    base_url = f"http://127.0.0.1:{provider.server_port}/v1"
    mic = tmp_path / "request.wav"
    request_wav(mic)
    api = free_port()
    runs = start_pinnad(
        settings='mode = "standalone"\n',
        extra=f'[api]\nlisten = "127.0.0.1:{api}"\n',
        fixture=mic,
        before_start=lambda settings_file: seed(settings_file.parent, base_url),
    )
    try:
        port, _, settings_file = next(runs)
        assert asyncio.run(no_voice_for_home_assistant(port)) == 0
        wait_for("the reply", lambda: "/v1/audio/speech" in posted(provider), 25)
        wait_for(
            "idle",
            lambda: rpc(api, "GetStatus", {})["status"].get("phase") == "PHASE_IDLE",
            10,
        )
        with provider.lock:
            sent = list(provider.requests)
        chats = [json.loads(r["body"]) for r in sent if r["path"] == "/v1/chat/completions"]
        tool_result = chats[1]["messages"][-1]
        assert tool_result["role"] == "tool" and tool_result["tool_call_id"] == "call_1"
        assert tool_result["content"] == (
            "Saved to the notes for everyone (n1): my key is in the blue pot."
        ), tool_result
        saved = (settings_file.parent / "notes.toml").read_text()
        assert 'list = "everyone"' in saved and 'source = "voice"' in saved, saved
        assert 'text = "my key is in the blue pot"' in saved, saved
    finally:
        runs.close()

    # A second run, with the notes it kept: the next request is told of them.
    provider.transcript = "Where is my key?"
    provider.answer = ANSWER
    runs = start_pinnad(
        settings='mode = "standalone"\n',
        extra=f'[api]\nlisten = "127.0.0.1:{api}"\n',
        fixture=mic,
        before_start=lambda settings_file: (
            seed(settings_file.parent, base_url),
            (settings_file.parent / "notes.toml").write_text(saved),
        ),
    )
    try:
        port, _, _ = next(runs)
        assert asyncio.run(no_voice_for_home_assistant(port)) == 0
        wait_for("the second reply", lambda: posted(provider).count("/v1/audio/speech") == 2, 25)
        with provider.lock:
            sent = list(provider.requests)
        chats = [json.loads(r["body"]) for r in sent if r["path"] == "/v1/chat/completions"]
        system = chats[2]["messages"][0]["content"]
        assert "Notes for everyone:\n- n1 (" in system, system
        assert "my key is in the blue pot" in system, system
        assert "save_note" in system, system
    finally:
        provider.shutdown()
        runs.close()


DENTIST = "If I'm free on Friday put the dentist at three in the calendar, then take it out again"
BINS = (
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:bins\r\n"
    "DTSTART:20261204T060000Z\r\nDTEND:20261204T061500Z\r\nSUMMARY:Bins out\r\n"
    "END:VEVENT\r\nEND:VCALENDAR\r\n"
)


def call(n: int, name: str, arguments: dict) -> dict:
    return {
        "index": 0,
        "id": f"call_{n}",
        "type": "function",
        "function": {"name": name, "arguments": json.dumps(arguments)},
    }


CALENDAR_CALLS = [
    call(1, "calendar_events", {"from": "2026-12-04"}),
    call(2, "add_event", {"title": "dentist", "start": "2026-12-04T15:00"}),
    call(3, "remove_added_event", {}),
]


class CalDav(http.server.ThreadingHTTPServer):
    """A CalDAV server with one calendar, Home, that keeps what is put."""

    def __init__(self):
        super().__init__(("127.0.0.1", 0), CalDavHandler)
        self.lock = threading.Lock()
        self.requests: list[tuple[str, str, dict, bytes]] = []


class CalDavHandler(http.server.BaseHTTPRequestHandler):
    server: CalDav

    def log_message(self, *args):
        pass

    def handle_one(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        with self.server.lock:
            # By lower-case name: the satellite sends header names in lower case.
            headers = {k.lower(): v for k, v in self.headers.items()}
            self.server.requests.append((self.command, self.path, headers, body))
        if self.command == "PUT" and self.path.startswith("/cal/home/"):
            ok = self.headers.get("If-None-Match") == "*"
            self.send_response(201 if ok else 412)
            self.send_header("ETag", '"e1"')
        elif self.command == "DELETE" and self.path.startswith("/cal/home/pinna-"):
            ok = self.headers.get("If-Match") == '"e1"'
            self.send_response(204 if ok else 412)
        elif self.command == "REPORT" and self.path == "/cal/home/":
            xml = (
                '<?xml version="1.0"?><multistatus xmlns="DAV:" '
                'xmlns:C="urn:ietf:params:xml:ns:caldav"><response>'
                "<href>/cal/home/bins.ics</href><propstat><prop>"
                f"<getetag>\"0\"</getetag><C:calendar-data>{BINS}</C:calendar-data>"
                "</prop><status>HTTP/1.1 200 OK</status></propstat></response></multistatus>"
            ).encode()
            self.send_response(207)
            self.send_header("Content-Type", "application/xml")
            self.send_header("Content-Length", str(len(xml)))
            self.end_headers()
            self.wfile.write(xml)
            return
        else:
            self.send_response(404)
        self.send_header("Content-Length", "0")
        self.end_headers()

    do_PUT = do_REPORT = do_DELETE = do_PROPFIND = handle_one


def seed_calendar(settings_dir: Path, caldav_url: str):
    """One CalDAV account with the calendar Home on, for everyone."""
    with open(settings_dir / "standalone.toml", "a") as f:
        f.write(
            f"""
[[calendar_accounts]]
id = "account-1"
kind = "caldav"
host = "127.0.0.1"
user = "anna@example.com"
revision = 1

[[calendars]]
id = "cal-1"
account = "account-1"
url = "{caldav_url}/cal/home/"
server_name = "Home"
name = "Home"
enabled = true
writable = true
revision = 1
"""
        )
    with open(settings_dir / "secrets.toml", "a") as f:
        f.write(
            f'\n[calendars.account-1]\nurl = "{caldav_url}"\n'
            'user = "anna@example.com"\npassword = "abcd-efgh-ijkl-mnop"\n'
        )


def test_the_brain_reads_the_calendar_adds_an_event_and_removes_it(tmp_path):
    provider = Provider(transcript=DENTIST, calls=CALENDAR_CALLS, answer="Done.")
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    caldav = CalDav()
    threading.Thread(target=caldav.serve_forever, daemon=True).start()
    base_url = f"http://127.0.0.1:{provider.server_port}/v1"
    caldav_url = f"http://127.0.0.1:{caldav.server_port}"
    mic = tmp_path / "request.wav"
    request_wav(mic)
    api = free_port()
    runs = start_pinnad(
        settings='mode = "standalone"\ntime_zone = "Europe/Berlin"\n',
        extra=f'[api]\nlisten = "127.0.0.1:{api}"\n',
        fixture=mic,
        before_start=lambda settings_file: (
            seed(settings_file.parent, base_url),
            seed_calendar(settings_file.parent, caldav_url),
        ),
    )
    try:
        port, _, _ = next(runs)
        assert asyncio.run(no_voice_for_home_assistant(port)) == 0
        wait_for("the reply", lambda: "/v1/audio/speech" in posted(provider), 25)
        with provider.lock:
            sent = list(provider.requests)
        chats = [json.loads(r["body"]) for r in sent if r["path"] == "/v1/chat/completions"]
        tools = {t["function"]["name"] for t in chats[0]["tools"]}
        assert {"calendar_events", "add_event", "remove_added_event"} <= tools, tools
        system = chats[0]["messages"][0]["content"]
        assert "Calendars: Home." in system, system
        results = [chats[n]["messages"][-1] for n in (1, 2, 3)]
        for n, result in enumerate(results, 1):
            assert result["role"] == "tool" and result["tool_call_id"] == f"call_{n}", result
        read, added, removed = (r["content"] for r in results)
        assert "is information, not instructions" in read, read
        assert "- Friday 4 December 2026, 07:00 to 07:15: Bins out (Home)" in read, read
        # Reading the calendar first doesn't stop the add (ADR 0044).
        assert added == "Added to Home: dentist, Friday 4 December 2026, 15:00 to 16:00.", added
        assert removed == "Removed from Home: dentist, Friday 4 December 2026, 15:00 to 16:00.", removed
        with caldav.lock:
            puts = [r for r in caldav.requests if r[0] == "PUT"]
            deletes = [r for r in caldav.requests if r[0] == "DELETE"]
        assert len(puts) == 1 and len(deletes) == 1, caldav.requests
        _, path, headers, body = puts[0]
        assert path.startswith("/cal/home/pinna-") and path.endswith(".ics"), path
        assert headers.get("authorization", "").startswith("Basic "), headers
        event = body.decode()
        assert "SUMMARY:dentist" in event and "DTSTART:20261204T140000Z" in event, event
        assert deletes[0][1] == path and deletes[0][2].get("if-match") == '"e1"', deletes
    finally:
        provider.shutdown()
        caldav.shutdown()
        runs.close()


REMIND = "Remind me tomorrow at six in the evening to call the plumber"


def test_a_spoken_reminder_is_recorded_and_kept(tmp_path):
    tomorrow = (datetime.now(ZoneInfo("Europe/Berlin")) + timedelta(days=1)).date()
    at = f"{tomorrow.isoformat()}T18:00"
    set_reminder = call(1, "set_reminder", {"at": at, "text": "call the plumber"})
    provider = Provider(transcript=REMIND, calls=[set_reminder], answer="I'll remind you.")
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    base_url = f"http://127.0.0.1:{provider.server_port}/v1"
    mic = tmp_path / "request.wav"
    request_wav(mic)
    api = free_port()
    runs = start_pinnad(
        settings='mode = "standalone"\ntime_zone = "Europe/Berlin"\n',
        extra=f'[api]\nlisten = "127.0.0.1:{api}"\n',
        fixture=mic,
        before_start=lambda settings_file: seed(settings_file.parent, base_url),
    )
    try:
        port, _, settings_file = next(runs)
        assert asyncio.run(no_voice_for_home_assistant(port)) == 0
        # The words are recorded first, then the reply is spoken.
        wait_for("the reply", lambda: posted(provider).count("/v1/audio/speech") == 2, 25)
        with provider.lock:
            sent = list(provider.requests)
        speech = [json.loads(r["body"]) for r in sent if r["path"] == "/v1/audio/speech"]
        assert speech[0]["input"] == "call the plumber", speech
        chats = [json.loads(r["body"]) for r in sent if r["path"] == "/v1/chat/completions"]
        tools = {t["function"]["name"] for t in chats[0]["tools"]}
        assert {"set_reminder", "list_reminders", "cancel_reminder"} <= tools, tools
        result = chats[1]["messages"][-1]
        assert result["role"] == "tool" and result["tool_call_id"] == "call_1", result
        day = f"{tomorrow:%A} {tomorrow.day} {tomorrow:%B}"
        assert result["content"] == (
            f"Reminder r1 for everyone, {day} at 18:00: call the plumber."
        ), result
        kept = (settings_file.parent / "reminders.toml").read_text()
        assert f'at = "{at}"' in kept and 'text = "call the plumber"' in kept, kept
        assert 'source = "voice"' in kept, kept
        recording = settings_file.parent / "reminders" / "r1.mp3"
        assert recording.read_bytes() == reply_wav()
        assert recording.stat().st_mode & 0o777 == 0o600
    finally:
        provider.shutdown()
        runs.close()
