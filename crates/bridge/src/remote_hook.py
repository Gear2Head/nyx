#!/usr/bin/env python3
"""Nyx's hook for the Claude Code of this machine, which its user added in Nyx.

It asks the Nyx at the other end of the SSH tunnel. Whatever goes wrong, it prints nothing and
the agent asks in its own terminal. It holds this machine's key, so only its owner may read it.
ASCII only: it comes through shells that know no other text.

  python3 ~/.nyx/hook.py install      adds the hooks to Claude Code's settings
  python3 ~/.nyx/hook.py uninstall    takes them out, and this file with its key
"""
import hashlib
import hmac
import json
import os
import secrets
import shutil
import socket
import sys
import time

PORT = @PORT@
MACHINE = "@MACHINE@"
KEY = b"@KEY@"
EVENTS = json.loads('@EVENTS@')
KEPT = json.loads('@KEPT@')
MAX_BODY = @MAX_BODY@
MAX_LINE = 1 << 20
QUICK = 2
WAIT = 120
# How Nyx's hooks are told from the user's own.
MARK = ".nyx/hook.py"


def proof(side, *parts):
    text = "\n".join((side,) + parts)
    return hmac.new(KEY, text.encode("utf-8"), hashlib.sha256).hexdigest()


def pack(value):
    return json.dumps(value, ensure_ascii=False)


def slim(given):
    """What Nyx uses of a hook's input: no output, no transcript, no prompt."""
    event = given.get("hook_event_name")
    out = {key: given[key] for key in KEPT if key in given}
    args = given.get("tool_input")
    if event in ("PermissionRequest", "PreToolUse") and args is not None:
        if len(pack(dict(out, tool_input=args)).encode("utf-8")) <= MAX_BODY:
            out["tool_input"] = args
    elif event == "PostToolUse" and isinstance(args, dict):
        # Only the file's or the program's name.
        did = {key: args[key] for key in ("file_path", "notebook_path", "path") if key in args}
        words = str(args.get("command", "")).split()
        if words:
            did["command"] = words[0]
        out["tool_input"] = did
    return out


def exchange(body, asks):
    port, ours = str(PORT), secrets.token_hex(32)
    with socket.create_connection(("127.0.0.1", PORT), QUICK) as link:
        lines = link.makefile("rb")

        def send(value):
            link.sendall(pack(value).encode("utf-8") + b"\n")

        def read(most):
            line = lines.readline(most)
            if not line.endswith(b"\n"):
                raise ValueError("cut")
            return json.loads(line.decode("utf-8"))

        send({"nonce": ours, "machine": MACHINE})
        hello = read(256)
        theirs = hello["nonce"]
        # Whoever took the port over learns nothing.
        if not hmac.compare_digest(hello["proof"], proof("nyx-server", port, ours, theirs)):
            raise ValueError("not Nyx")
        send({"proof": proof("nyx-client", port, theirs, ours, body), "body": body})
        if not asks:
            return ""
        link.settimeout(WAIT)
        answer = read(MAX_LINE)
        reply = answer["reply"]
        expected = proof("nyx-reply", port, ours, theirs, reply)
        if not hmac.compare_digest(answer["proof"], expected):
            raise ValueError("not Nyx")
        return reply


def hook():
    given = json.loads(sys.stdin.buffer.read().decode("utf-8"))
    asks = given.get("hook_event_name") in ("PermissionRequest", "PreToolUse")
    reply = exchange(pack(slim(given)), asks)
    if reply:
        say(reply)


def say(text):
    sys.stdout.buffer.write(text.encode("utf-8") + b"\n")
    sys.stdout.buffer.flush()


def mine(entry):
    return isinstance(entry, dict) and MARK in str(entry.get("command", ""))


def settle(install):
    """Puts Nyx's hooks into Claude Code's settings, or takes them out; the rest stays."""
    base = os.environ.get("CLAUDE_CONFIG_DIR") or os.path.join(os.path.expanduser("~"), ".claude")
    path = os.path.realpath(os.path.join(base, "settings.json"))
    there = os.path.exists(path)
    settings = {}
    if there:
        with open(path, encoding="utf-8") as file:
            settings = json.load(file)
    hooks = settings.setdefault("hooks", {})
    for event in list(hooks):
        groups = []
        for group in hooks[event]:
            left = [entry for entry in group["hooks"] if not mine(entry)]
            if left or not group["hooks"]:
                groups.append(dict(group, hooks=left))
        hooks[event] = groups
        if not groups:
            del hooks[event]
    if install:
        command = 'python3 "%s"' % os.path.join(os.path.expanduser("~"), MARK)
        for event, matcher, timeout in EVENTS:
            group = {"hooks": [{"type": "command", "command": command, "timeout": timeout}]}
            if matcher is not None:
                group["matcher"] = matcher
            hooks.setdefault(event, []).append(group)
    if not hooks:
        del settings["hooks"]
    if not there and not settings:
        return
    os.makedirs(os.path.dirname(path), exist_ok=True)
    new = path + ".nyx-tmp"
    with open(new, "w", encoding="utf-8") as file:
        json.dump(settings, file, ensure_ascii=False, indent=2)
        file.write("\n")
    if there:
        shutil.copymode(path, new)
        shutil.copy2(path, path + ".nyx-yedek-%d" % int(time.time()))
    os.replace(new, path)


def main():
    if len(sys.argv) < 2:
        try:
            hook()
        except Exception:
            pass
        return 0
    own = os.path.realpath(__file__)
    try:
        if sys.argv[1] == "install":
            os.chmod(own, 0o600)
            settle(True)
            say("Nyx: kancalar kuruldu. \u015eimdi t\u00fcneli a\u00e7.")
        elif sys.argv[1] == "uninstall":
            settle(False)
            os.remove(own)
            say("Nyx: kancalar ve anahtar kald\u0131r\u0131ld\u0131.")
        else:
            say(__doc__)
    except Exception as why:
        say("Nyx: Claude Code ayar\u0131 de\u011fi\u015ftirilemedi: %s" % why)
        return 1
    return 0


sys.exit(main())
