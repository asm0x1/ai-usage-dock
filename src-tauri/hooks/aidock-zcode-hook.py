#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""ZCode hook -> AI Usage Dock agent status sender.

ZCode invokes this script for hook events (UserPromptSubmit / PreToolUse /
PostToolUse / PostToolUseFailure / PermissionRequest / Stop / SessionStart).
It reads the hook JSON from stdin, reduces it to a tiny status datagram
(hook_event_name, session_id, tool_name, detail, cwd) and sends it via UDP
to the AI Usage Dock app on 127.0.0.1:18788.

Best effort only: any error is swallowed and the script always exits 0, so
it can never block or break a ZCode turn.
"""
import json
import os
import re
import socket
import sys

HOST = "127.0.0.1"
PORT = int(os.environ.get("AIDOCK_AGENT_PORT", "18788"))
MAXLEN = 60

EVENTS = {
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "Stop",
    "SessionStart",
    "SessionEnd",
}
TOOL_EVENTS = {"PreToolUse", "PermissionRequest"}


def clip(s):
    s = re.sub(r"\s+", " ", str(s or "")).strip()
    return (s[: MAXLEN - 1] + "…") if len(s) > MAXLEN else s


def sanitize(s):
    # Mask long credentials / bearer tokens before they reach the UI.
    s = str(s or "")
    s = re.sub(r"(?i)(bearer\s+)[A-Za-z0-9_\-\.=]{8,}", r"\1***", s)
    s = re.sub(r"\b(sk-|ghp_|gho_|xox[bp]-|AKIA)[A-Za-z0-9_\-]{8,}", r"\1***", s)
    return s


def basename(p):
    p = str(p or "").rstrip("/\\")
    return re.split(r"[\\/]", p)[-1] if p else ""


def describe(tool, ti):
    if not isinstance(ti, dict):
        ti = {}
    t = str(tool or "")
    if t == "Bash":
        return clip(sanitize(ti.get("command") or ""))
    if t in ("Edit", "Write", "Read", "MultiEdit", "NotebookEdit"):
        p = ti.get("file_path") or ti.get("path") or ti.get("notebook_path") or ""
        return clip(basename(p) or p)
    if t in ("Grep", "Glob"):
        return clip(ti.get("pattern") or ti.get("path") or "")
    if t == "WebFetch":
        u = str(ti.get("url") or "")
        m = re.match(r"https?://([^/]+)", u)
        return clip(m.group(1) if m else u)
    if t == "WebSearch":
        return clip(ti.get("query") or "")
    if t in ("Agent", "Task"):
        return clip(ti.get("description") or ti.get("subagent_type") or "")
    for key in ("command", "file_path", "path", "pattern", "url", "query", "description", "prompt"):
        v = ti.get(key)
        if isinstance(v, str) and v.strip():
            if key in ("file_path", "path"):
                v = basename(v)
            return clip(sanitize(v))
    return ""


def emit(payload):
    data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        sock.settimeout(0.25)
        sock.sendto(data, (HOST, PORT))
    except OSError:
        pass
    finally:
        sock.close()


def main():
    try:
        raw = sys.stdin.buffer.read()
    except Exception:
        return 0
    if not raw:
        return 0
    try:
        msg = json.loads(raw.decode("utf-8", "replace"))
    except Exception:
        return 0
    if not isinstance(msg, dict):
        return 0
    event = str(msg.get("hook_event_name") or msg.get("hookEventName") or msg.get("event") or "")
    if event not in EVENTS:
        # Still forward unknown events so newer ZCode versions keep working,
        # the app ignores what it does not understand.
        if not event:
            return 0
    session_id = str(msg.get("session_id") or msg.get("sessionId") or "unknown")
    tool = ""
    detail = ""
    if event in TOOL_EVENTS:
        tool = str(msg.get("tool_name") or msg.get("toolName") or "")
        ti = msg.get("tool_input")
        if ti is None:
            ti = msg.get("toolInput")
        detail = describe(tool, ti)[:MAXLEN]
    cwd = str(msg.get("cwd") or msg.get("workspace") or "")
    emit(
        {
            "hook_event_name": event,
            "session_id": session_id,
            "tool_name": tool,
            "detail": detail,
            "cwd": cwd,
        }
    )
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception:
        sys.exit(0)
