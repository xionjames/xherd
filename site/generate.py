#!/usr/bin/env python3
"""Writes the built-in plugins, read from plugins/*/xherd-plugin.json, into plugins.html."""
import html, json, pathlib, re, sys

root = pathlib.Path(__file__).resolve().parent.parent
kinds = [("runtime", "Runtimes"), ("provider", "Model providers"), ("host", "Git hosts"),
         ("tracker", "Issue trackers"), ("toolchain", "Toolchains"), ("view", "Views")]

def text(s):
    """Escaped, with `backticked` words as code."""
    return re.sub(r"`([^`]*)`", r"<code>\1</code>", html.escape(s))

found = {}
for f in sorted(root.glob("plugins/*/xherd-plugin.json")):
    p = json.loads(f.read_text())
    found.setdefault(p["kind"], []).append(p)

unknown = set(found) - {k for k, _ in kinds}
if unknown:
    sys.exit(f"site/generate.py: add a heading for plugin kind(s) {sorted(unknown)}")

out = []
for kind, title in kinds:
    if kind not in found:
        continue
    out.append(f'<h3>{title}</h3>\n<ul class="facts">')
    for p in found[kind]:
        url = f"https://github.com/xionjames/xherd/tree/main/plugins/{p['name']}"
        out.append(f'<li><strong><a href="{html.escape(url)}">{html.escape(p["name"])}</a></strong>'
                   f'{text(p.get("description", ""))}</li>')
    out.append("</ul>")

page = pathlib.Path(sys.argv[1])
body = page.read_text()
assert "<!--BUILTIN-->" in body
page.write_text(body.replace("<!--BUILTIN-->", "\n".join(out)))
