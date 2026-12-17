"""Shared synthetic subset of OpenCode 2.5.1. No real sessions."""
import json

SCHEMA = """
  PRAGMA journal_mode=WAL;
  CREATE TABLE session_v2(id TEXT PRIMARY KEY, time_created INTEGER, fork_session_id TEXT);
  CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,
    time_created INTEGER,time_updated INTEGER,data TEXT);
  INSERT INTO session_v2 VALUES ('child',2000,'PRIVATE'),('other',1000,NULL);
"""
INSERT = "INSERT INTO session_message VALUES (?,?,'assistant',?,?,?,?)"


def message(created, completed, route="openai", copies=1):
    return dict(time=dict(created=created, completed=completed),
                model=dict(id="gpt-5", providerID=route),
                content=[dict(text="PRIVATE" * copies)],
                tokens=dict(input=400, output=50, reasoning=30, cache=dict(read=600, write=0)))


def insert(db, mid, sid, event):
    stamps = event["time"]
    db.execute(INSERT, (mid, sid, 1, stamps["created"], stamps["completed"], json.dumps(event)))
