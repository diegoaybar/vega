"""Plays a generated video in the Windows or Linux build and checks the controls.

    python scripts/smoke-test.py <path to vega> <screenshot.png>

Starts Vega on mpv's lavfi test source with a subtitle, talks to it over mpv's
JSON IPC (a named pipe on Windows, a Unix socket elsewhere) and checks that
playback runs, the controls show, the subtitle moves above them, the window
can be captured with the controls drawn, and clicking Skip Intro seeks.
"""

import json
import os
import socket
import subprocess
import sys
import tempfile
import time

WINDOWS = os.name == "nt"


class Ipc:
    def __init__(self, path):
        deadline = time.time() + 30
        while True:
            try:
                if WINDOWS:
                    self.pipe = open(path, "r+b", buffering=0)
                else:
                    self.sock = socket.socket(socket.AF_UNIX)
                    self.sock.connect(path)
                    self.pipe = self.sock.makefile("rwb", buffering=0)
                return
            except OSError:
                if time.time() > deadline:
                    raise
                time.sleep(0.3)

    def call(self, *args):
        self.pipe.write((json.dumps({"command": list(args), "request_id": 1}) + "\n").encode())
        while True:
            reply = json.loads(self.pipe.readline())
            if reply.get("request_id") == 1:
                if reply.get("error") not in ("success", None):
                    raise RuntimeError(f"{args}: {reply['error']}")
                return reply.get("data")

    def get(self, name):
        try:
            return self.call("get_property", name)
        except RuntimeError:
            return None


def wait_for(what, check, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.2)
    raise SystemExit(f"FAIL: {what}")


def main():
    vega, shot = sys.argv[1], os.path.abspath(sys.argv[2])
    work = tempfile.mkdtemp(prefix="vega-smoke-")
    subs = os.path.join(work, "test.srt")
    with open(subs, "w", encoding="utf-8") as f:
        f.write("1\n00:00:00,500 --> 00:01:00,000\nWill turn to whisper in your ear\n")
    ipc_path = r"\\.\pipe\vega-smoke" if WINDOWS else os.path.join(work, "ipc.sock")
    env = dict(os.environ, VEGA_CONFIG_DIR=os.path.join(work, "config"))
    env["LOCALAPPDATA" if WINDOWS else "XDG_DATA_HOME"] = os.path.join(work, "data")
    player = subprocess.Popen(
        [
            vega,
            f"--input-ipc-server={ipc_path}",
            f"--sub-file={subs}",
            "--mute=yes",
            "--geometry=1280x720",
            "av://lavfi:testsrc2=size=1280x720:rate=24:duration=60",
        ],
        env=env,
    )
    try:
        ipc = Ipc(ipc_path)
        wait_for("playback starts", lambda: (ipc.get("time-pos") or 0) > 1)
        print("vo:", ipc.get("current-vo"), "| hwdec:", ipc.get("hwdec-current"))

        # Like a user: the pointer over the window, so the controls stay up.
        dims, scale = ipc.get("osd-dimensions"), ipc.get("display-hidpi-scale") or 1
        w, h = dims["w"], dims["h"]
        ipc.call("mouse", int(w / 3), int(h / 3))

        anime = {"title": "Serial Experiments Lain", "episode": 10, "episode_title": "Love"}
        ipc.call("set_property", "user-data/vega/anime", json.dumps(anime))
        ipc.call("script-message", "vega", "action-show", "Skip Intro", "seek 40 absolute", "0")
        ipc.call("script-message", "vega", "controls", "show")
        ipc.call("set_property", "pause", True)
        wait_for("controls show", lambda: ipc.get("user-data/vega/controls-visible") == "yes")
        wait_for("subtitle moves above the controls", lambda: (ipc.get("sub-pos") or 100) < 100)
        time.sleep(1)
        if ipc.get("user-data/vega/controls-visible") != "yes":
            raise SystemExit("FAIL: controls hid while the pointer was over the window")
        ipc.call("screenshot-to-file", shot, "window")
        wait_for("screenshot written", lambda: os.path.isfile(shot) and os.path.getsize(shot) > 10000)

        # Click Skip Intro where vega.lua draws it: above the track buttons.
        buttons_top = h - (14 + 32 + 10 + 30) * scale
        x, y = w - (14 + 40) * scale, buttons_top - (14 + 19) * scale
        ipc.call("mouse", int(x), int(y))
        ipc.call("keydown", "MBTN_LEFT")
        ipc.call("keyup", "MBTN_LEFT")
        wait_for("Skip Intro click seeks", lambda: abs((ipc.get("time-pos") or 0) - 40) < 1.5)

        ipc.call("quit")
        code = player.wait(timeout=20)
        if code != 0:
            raise SystemExit(f"FAIL: exit code {code}")
        print("PASS: playback, controls, subtitle lift, screenshot, Skip Intro click, clean exit")
    finally:
        if player.poll() is None:
            player.kill()


if __name__ == "__main__":
    main()
