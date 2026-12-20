# Terminal quota and token status

Use the source build and an existing [authenticated live dashboard](dashboard.md). Start `serve` with `--dashboard --scrape-token-file` and the usual inputs. Keep the token file private. No provider settings or shell files are modified by the exporter.

```sh
agent-usage-exporter status --scrape-token-file "$HOME/.config/ai-exporter/scrape.token" --port 9108 --format json
```

The client reads the in-memory meters at `127.0.0.1` once. It uses no proxy, follows no redirects and reads no session files. Use the same dedicated port as the trusted dashboard. The HTTP deadline defaults to 100 ms. Set `--timeout-ms` between 10 and 1000. An offline, unauthorized or malformed response leaves prompt text empty. JSON gives `online=false` and Waybar gets an empty offline widget. An unreadable or unsafe token file is a configuration error.

Use `--agent claude --bucket five_hour` to select one quota. A ratio gives the percentage remaining and its complement used in that window. A balance in units has no inferred percentage. Reset times round up to minutes. Expired and ambiguous readings show unavailable. A true zero still shows 0.0% left. JSON includes observation and reset times in Unix seconds. Token counters always cover the **whole running process**, even with a quota filter. They restart with the exporter. Do not sum windows or infer a subscription balance from tokens.

## Shell and widget examples

Add only the desired fragment to existing configuration. For Bash or Zsh, call this helper from your existing prompt hook. The same compact command can follow an existing Claude Code or Antigravity status line handler. Continue passing provider input to the [quota capture helper](preview.md#claude-code-quota) as before. Status does not consume that input.

```sh
agent_usage_status() {
    agent-usage-exporter status --scrape-token-file "$HOME/.config/ai-exporter/scrape.token" --format compact
}
```

For a [Starship custom module](https://starship.rs/config/#custom-commands), include the module in your existing format. Starship and tmux use the same plain single-line output as compact mode.

```toml
[custom.agent_usage]
command = 'agent-usage-exporter status --format starship --scrape-token-file "$HOME/.config/ai-exporter/scrape.token"'
when = true
format = '[$output]($style) '
```

Append to the existing tmux right status. Check `tmux show-options -gv status-right-length` first. A 40-character limit cuts off part of a single weekly reading. The example allows 150 characters. Keep any larger limit you already use. On narrow terminals select one meter with `--agent` and `--bucket`.

```tmux
set -g status-right-length 150
set -ag status-right ' #(agent-usage-exporter status --format tmux --scrape-token-file "$HOME/.config/ai-exporter/scrape.token")'
```

For a [Waybar custom module](https://github.com/Alexays/Waybar/wiki/Module:-Custom), register the module in an existing bar.

```json
{"custom/agent-usage":{"exec":"agent-usage-exporter status --format waybar --scrape-token-file \"$HOME/.config/ai-exporter/scrape.token\"","return-type":"json","interval":10}}
```

Run `cargo test --locked --test operator` to check the live dashboard, private token permissions, stale and exhausted readings, a stopped listener and a stalled connection. Remove the added module or invocation to roll back.

In isolated Linux trials the Bash and Zsh helpers, a Starship prompt, an attached tmux terminal and Waybar on a headless Sway desktop all displayed `35.0% left 65.0% used reset 10h00m` for the same synthetic weekly meter. The tmux trial used a 190-column terminal with the 150-character limit above. Restore the previous limit when removing the module.

A synthetic Linux amd64 release trial on 2026-12-19 timed 100 fresh invocations against a weekly meter with 35% left. Median and p95 were 1.87 and 4.16 ms online, and 1.44 and 2.47 ms with the server stopped. This measures command startup and rendering on one VM.
