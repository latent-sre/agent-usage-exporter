"""Synthetic weekly report and optional MCP client acceptance check."""
import asyncio
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from weekly import week
from datetime import date


async def client(command):
    from mcp.client.session import ClientSession
    from mcp.client.stdio import StdioServerParameters, stdio_client

    params = StdioServerParameters(command=command[0], args=command[1:] + ["--mcp"])
    async with stdio_client(params) as (read, write), ClientSession(read, write) as session:
        await session.initialize()
        tools = (await session.list_tools()).tools
        assert {t.name for t in tools} == {"get_usage", "get_project_usage", "get_costs", "get_coverage"}
        for name, args in [("get_usage", {}), ("get_costs", {}), ("get_coverage", {}),
                           ("get_project_usage", {"project": 1})]:
            result = await session.call_tool(name, args)
            assert not result.is_error and "PRIVATE" not in str(result.content)
            assert "80" in str(result.content) or name == "get_coverage"
        missing = await session.call_tool("get_project_usage", {"project": 9})
        assert not missing.is_error and not json.loads(missing.content[0].text)["available"]
        rejected = await session.call_tool("get_project_usage", {"project": "invalid"})
        assert rejected.is_error
        for arg in ("account", "history_dir", "sql", "until"):
            override = await session.call_tool("get_usage", {arg: "other"})
            assert override.is_error, arg
        assert (await session.call_tool("read_file", {})).is_error


def check(root):
    assert week(date(2026, 3, 15)) == (date(2026, 3, 2), date(2026, 3, 9))
    assert week(date(2026, 11, 2)) == (date(2026, 10, 26), date(2026, 11, 2))
    binary = str(Path(sys.argv[1]).resolve())
    rows = []
    for i, at in enumerate(("2026-03-02T05:59:59Z", "2026-03-02T06:00:00Z",
                            "2026-03-09T04:59:59Z", "2026-03-09T05:00:00Z")):
        rows.append(json.dumps(dict(type="assistant", timestamp=at, requestId=f"PRIVATE-{i}",
                                   message=dict(id=str(i), model="demo", usage=dict(output_tokens=40)))))
    (root / "rows").write_text("\n".join(rows + rows) + "\n")
    subprocess.run([binary, "import", "--claude", "rows", "--project", "PRIVATE-p", "--task", "PRIVATE-t"],
                   check=True, cwd=root, stdout=subprocess.DEVNULL)
    command = [sys.executable, "-B", str(Path(__file__).with_name("weekly.py").resolve()),
               "--binary", binary, "--history-dir", str(root / "history"), "--as-of", "2026-03-09",
               "--zone", "America/Chicago"]
    raw = subprocess.check_output(command)
    view = json.loads(raw)
    assert b"PRIVATE" not in raw and view["total"]["tokens"] == 80
    assert view["total"]["events"] == 2 and view["work"][0]["task"] == 1
    assert view["total"]["estimated_nano_usd"] is None and view["total"]["unpriced_tokens"] == 80
    assert b"80 tokens" in subprocess.check_output(command + ["--markdown"])
    if "--mcp" in sys.argv:
        asyncio.run(client(command))


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp))
    print("Weekly checks passed")
