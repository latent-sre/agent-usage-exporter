"""One private, complete calendar week. Optional read-only MCP over stdio."""
import argparse
import datetime as dt
import json
import subprocess
import sys
import time
from zoneinfo import ZoneInfo


def week(today):
    end = today - dt.timedelta(days=today.weekday())
    return end - dt.timedelta(days=7), end


def snapshot(args):
    zone = ZoneInfo(args.zone)
    start, end = week(args.as_of or dt.datetime.now(zone).date())
    cmd = [args.binary, "report", "--history-dir", args.history_dir,
           "--zone", args.zone, "--since", start.isoformat(), "--until", end.isoformat(),
           "--workloads", "--daily"]
    for option in ("account", "profile", "key_file", "work_map", "prices"):
        if value := getattr(args, option):
            cmd.extend(["--" + option.replace("_", "-"), value])
    report = json.loads(subprocess.check_output(cmd, stderr=subprocess.DEVNULL, timeout=90))
    if report["since"] != str(start) or report["until"] != str(end) or report["zone"] != args.zone:
        raise ValueError
    total = report["total"]
    rows = report["work"]
    if not report["work_truncated"]:
        for field in ("tokens", "events", "unpriced_tokens", "incomplete_events"):
            if sum(row["usage"][field] for row in rows) != total[field]:
                raise ValueError
    last = report["source_lifetime"]["last_import"]
    boundary = dt.datetime.combine(end, dt.time.min, zone).timestamp()
    # Restrict the MCP view to these fields. Never return the raw report or config.
    period = dict(since=str(start), until=str(end), zone=args.zone, scope=report["scope"],
                  generated_at=int(time.time()), coverage=report["coverage"],
                  pending=report["pending"], conflicts=report["conflicts"],
                  excluded_undated=report["unknown_time"], last_import=last,
                  import_before_end=None if last is None else last < boundary,
                  work_truncated=report["work_truncated"], unmatched_rules=report["work_unmatched"],
                  reassigned_events=report["work_override_events"])

    def amounts(group):
        return {k: group[k] for k in ("events", "tokens", "estimated_nano_usd",
                                      "unpriced_tokens", "incomplete_events")}

    return dict(period=period, total=amounts(total),
                work=[dict(project=row["project"], task=row["task"], **amounts(row["usage"]))
                      for row in rows])


def markdown(view):
    p = view["period"]
    t = view["total"]
    print(f"# Weekly usage from {p['since']} to {p['until']} (exclusive) · {p['zone']}\n")
    print(f"**{t['tokens']:,} tokens** across {t['events']:,} credited events. "
          f"{t['unpriced_tokens']:,} unpriced tokens and {t['incomplete_events']:,} incomplete events.\n")
    print(f"Coverage {p['coverage']}. Pending deliveries {p['pending']}. "
          f"Conflicts {p['conflicts']}. Undated credits excluded {p['excluded_undated']}. "
          f"Unmatched work rules {p['unmatched_rules']}.\n")
    if p["import_before_end"] is not False:
        print("A complete import through the end of this week is unconfirmed.\n")
    if p["work_truncated"]:
        print("More than 256 pairs. Work totals withheld. Use a narrower report.")
        return
    print("| Project | Task | Events | Tokens | Estimated nano-USD | Unpriced tokens |")
    print("| --- | --- | ---: | ---: | ---: | ---: |")
    for row in view["work"]:
        fields = ("project", "task", "events", "tokens", "estimated_nano_usd", "unpriced_tokens")
        print("| " + " | ".join("Unknown" if row[f] is None else str(row[f]) for f in fields) + " |")


def serve(view):
    from mcp import types
    from mcp.server import MCPServer

    class WeeklyServer(MCPServer):
        async def list_tools(self):
            tools = await super().list_tools()
            for tool in tools:
                tool.input_schema["additionalProperties"] = False
            return tools

        async def call_tool(self, name, arguments, context=None):
            # The SDK may silently ignore extra arguments. Never satisfy a
            # request for another scope with results from the configured one.
            permitted = name in ("get_usage", "get_costs", "get_coverage") and not arguments
            if name == "get_project_usage":
                permitted = (set(arguments) == {"project"} and type(arguments["project"]) is int
                             and arguments["project"] > 0)
            if not permitted:
                return types.CallToolResult(is_error=True, content=[
                    types.TextContent(type="text", text="Unsupported tool or scope.")])
            return await super().call_tool(name, arguments, context)

    server = WeeklyServer("Weekly usage", log_level="ERROR")

    @server.tool()
    def get_usage() -> dict:
        """Read the fixed historical week. No live balance or provider calls."""
        return view

    @server.tool()
    def get_project_usage(project: int) -> dict:
        """Read task totals for one positive report-local project number."""
        rows = [r for r in view["work"] if r["project"] == project and project > 0]
        return dict(period=view["period"], available=bool(rows), work=rows)

    @server.tool()
    def get_costs() -> dict:
        """Read priced estimates in billionths of a US dollar and unpriced coverage."""
        return dict(period=view["period"], total=view["total"])

    @server.tool()
    def get_coverage() -> dict:
        """Read the interval, import time and accounting limits of this snapshot."""
        return view["period"]

    server.run(transport="stdio")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--binary", required=True)
    parser.add_argument("--history-dir", required=True)
    parser.add_argument("--zone", default="UTC")
    parser.add_argument("--as-of", type=dt.date.fromisoformat, help="Monday boundary on or before this local date")
    for flag in ("profile", "account", "key-file", "prices", "work-map"):
        parser.add_argument("--" + flag)
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--markdown", action="store_true")
    output.add_argument("--mcp", action="store_true")
    args = parser.parse_args()
    try:
        view = snapshot(args)
        if args.mcp:
            serve(view)
        elif args.markdown:
            markdown(view)
        else:
            print(json.dumps(view))
    except (KeyError, ImportError, OSError, ValueError, TypeError, OverflowError,
            subprocess.SubprocessError):
        sys.exit("Weekly report unavailable. Check the binary, private scope, dates and optional MCP installation.")


if __name__ == "__main__":
    main()
