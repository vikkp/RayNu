#!/usr/bin/env bash
# Sync the customer guides (docs/customer/*.md) -> site/docs.json.
# The public Open Operating Manual (site/docs.html + site/docs.js) renders
# that JSON. ADR-029 section 4. Python standard library only.
# Usage:
#   ./tools/sync-docs-site.sh           # write site/docs.json
#   ./tools/sync-docs-site.sh --check   # exit 1 if site/docs.json is stale
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${ROOT}/docs/customer"
OUT="${ROOT}/site/docs.json"
CHECK=0

case "${1:-}" in
  "") ;;
  --check) CHECK=1 ;;
  *)
    echo "usage: ./tools/sync-docs-site.sh [--check]" >&2
    exit 2
    ;;
esac

if [[ ! -d "$SRC" ]]; then
  echo "error: missing $SRC" >&2
  exit 1
fi

export DOCS_ROOT="$ROOT"
export DOCS_SRC="$SRC"
export DOCS_OUT="$OUT"
export DOCS_CHECK="$CHECK"

python3 - <<'ENDPYTHON'
import json
import os
import posixpath
import re
import sys
import unicodedata
from pathlib import Path

root = Path(os.environ["DOCS_ROOT"])
src_dir = Path(os.environ["DOCS_SRC"])
out_path = Path(os.environ["DOCS_OUT"])
check = os.environ["DOCS_CHECK"] == "1"

REPO = "https://github.com/vikkp/RayNu"
SRC_REL = "docs/customer"

# (slug, group, title) in operator order.
GUIDES = [
    ("operator", "Operate", "Operator Manual"),
    ("install", "Deploy", "Install Guide"),
    ("cabling", "Deploy", "Cabling"),
    ("port-roles", "Deploy", "Port Roles"),
    ("idrac-nic", "Deploy", "iDRAC NIC Selection"),
    ("support-matrix", "Reference", "Support Matrix"),
    ("support-policy", "Reference", "Releases & Support"),
]
SLUGS = {g[0] for g in GUIDES}


class DocError(Exception):
    pass


def slugify(text):
    text = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode()
    text = text.lower().replace("&", " and ")
    text = re.sub(r"[^a-z0-9\s_-]", "", text)
    return re.sub(r"[\s_-]+", "-", text).strip("-") or "section"


# ---- inline -------------------------------------------------------------

PUNCT = set("!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~")


def find_code_end(s, i):
    """At a backtick run, return (run, end_index) or (run, -1)."""
    n = 0
    while i + n < len(s) and s[i + n] == "`":
        n += 1
    j = i + n
    while j < len(s):
        if s[j] == "`":
            m = 0
            while j + m < len(s) and s[j + m] == "`":
                m += 1
            if m == n:
                return n, j
            j += m
        else:
            j += 1
    return n, -1


def skip(s, i):
    """Index after an escape or code span at i, else i."""
    if s[i] == "\\" and i + 1 < len(s) and s[i + 1] in PUNCT:
        return i + 2
    if s[i] == "`":
        n, end = find_code_end(s, i)
        return end + n if end >= 0 else i + n
    return i


def find_close(s, i, mark):
    """Index of the closing emphasis mark, or -1."""
    j = i
    while j < len(s):
        k = skip(s, j)
        if k != j:
            j = k
            continue
        if s.startswith(mark, j) and j > i and not s[j - 1].isspace():
            if len(mark) == 1 and s.startswith(mark * 2, j):
                inner = find_close(s, j + 2, mark * 2)
                if inner >= 0:
                    j = inner + 2
                    continue
            if mark[0] == "_":
                after = j + len(mark)
                if after < len(s) and s[after].isalnum():
                    j += 1
                    continue
            if len(mark) == 2 and s.startswith(mark[0] * 3, j):
                return j + 1
            return j
        j += 1
    return -1


def parse_link(s, i):
    """At '[', return (label, target, next_index) or None."""
    depth = 0
    j = i
    while j < len(s):
        k = skip(s, j)
        if k != j:
            j = k
            continue
        if s[j] == "[":
            depth += 1
        elif s[j] == "]":
            depth -= 1
            if depth == 0:
                break
        j += 1
    else:
        return None
    if not s.startswith("(", j + 1):
        return None
    depth = 0
    k = j + 1
    while k < len(s):
        if s[k] == "(":
            depth += 1
        elif s[k] == ")":
            depth -= 1
            if depth == 0:
                break
        k += 1
    else:
        return None
    target = s[j + 2:k].strip()
    m = re.match(r'^(\S+)\s+"[^"]*"$', target)
    if m:
        target = m.group(1)
    if target.startswith("<") and target.endswith(">"):
        target = target[1:-1]
    if not target:
        return None
    return s[i + 1:j], target, k + 1


def link_span(ctx, target, spans):
    span = {"type": "link"}
    scheme = re.match(r"^([a-zA-Z][a-zA-Z0-9+.-]*):", target)
    if scheme:
        if scheme.group(1).lower() not in ("http", "https", "mailto"):
            raise DocError(f"{ctx['file']}: unsupported link scheme in {target}")
        span["href"] = target
        span["spans"] = spans
        return span
    if target.startswith("//"):
        raise DocError(f"{ctx['file']}: protocol-relative link {target}")
    path, _, frag = target.partition("#")
    if path:
        rel = posixpath.normpath(posixpath.join(SRC_REL, path))
        if rel.startswith("../") or rel == ".." or path.startswith("/"):
            raise DocError(f"{ctx['file']}: link leaves the repository: {target}")
    else:
        rel = f"{SRC_REL}/{ctx['slug']}.md"
    folder, name = posixpath.split(rel)
    stem = name[:-3] if name.endswith(".md") else None
    if folder == SRC_REL and stem in SLUGS:
        span["href"] = f"#{stem}" + (f"/{frag}" if frag else "")
        span["doc"] = stem
        if frag:
            span["anchor"] = frag
        ctx["links"].append(span)
    else:
        full = root / rel
        if not full.exists():
            raise DocError(f"{ctx['file']}: broken link {target}")
        kind = "tree" if full.is_dir() else "blob"
        span["href"] = f"{REPO}/{kind}/main/{rel}" + (f"#{frag}" if frag else "")
    span["spans"] = spans
    return span


def inline(ctx, s, in_link=False):
    out = []
    buf = []

    def flush():
        if buf:
            out.append({"type": "text", "text": "".join(buf)})
            buf.clear()

    i = 0
    while i < len(s):
        c = s[i]
        if c == "\\" and i + 1 < len(s) and s[i + 1] in PUNCT:
            buf.append(s[i + 1])
            i += 2
            continue
        if c == "`":
            n, end = find_code_end(s, i)
            if end < 0:
                buf.append("`" * n)
                i += n
                continue
            code = s[i + n:end]
            if len(code) > 2 and code[0] == " " and code[-1] == " " and code.strip():
                code = code[1:-1]
            flush()
            out.append({"type": "code", "text": code})
            i = end + n
            continue
        if c == "[" and not in_link:
            link = parse_link(s, i)
            if link:
                label, target, nxt = link
                flush()
                out.append(link_span(ctx, target, inline(ctx, label, True)))
                i = nxt
                continue
        if c in "*_":
            prev = s[i - 1] if i else " "
            if not (c == "_" and prev.isalnum()):
                mark = c * 2 if s.startswith(c * 2, i) else c
                start = i + len(mark)
                if start < len(s) and not s[start].isspace():
                    end = find_close(s, start, mark)
                    if end > start:
                        flush()
                        kind = "strong" if len(mark) == 2 else "em"
                        out.append({"type": kind, "spans": inline(ctx, s[start:end], in_link)})
                        i = end + len(mark)
                        continue
                buf.append(mark)
                i = start
                continue
        buf.append(c)
        i += 1
    flush()
    return out


def plain(spans):
    return "".join(sp["text"] if "text" in sp else plain(sp["spans"]) for sp in spans)


# ---- blocks -------------------------------------------------------------

FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})\s*([^`\s]*)[^`]*$")
HEADING = re.compile(r"^ {0,3}(#{1,6})\s+(.*?)(?:\s+#+)?\s*$")
HR = re.compile(r"^ {0,3}([-*_])(?:\s*\1){2,}\s*$")
QUOTE = re.compile(r"^ {0,3}>\s?(.*)$")
ITEM = re.compile(r"^( *)([-*+]|\d{1,9}[.)])\s+(.*)$")
TABLE_SEP = re.compile(r"^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$")


def cells(line):
    line = line.strip()
    if line.startswith("|"):
        line = line[1:]
    if line.endswith("|") and not line.endswith("\\|"):
        line = line[:-1]
    out, cur, i = [], [], 0
    while i < len(line):
        if line.startswith("\\|", i):
            cur.append("|")
            i += 2
            continue
        k = skip(line, i)
        if k != i:
            cur.append(line[i:k].replace("\\|", "|"))
            i = k
            continue
        if line[i] == "|":
            out.append("".join(cur).strip())
            cur = []
        else:
            cur.append(line[i])
        i += 1
    out.append("".join(cur).strip())
    return out


def is_table(lines, i):
    return (
        i + 1 < len(lines)
        and "|" in lines[i]
        and "|" in lines[i + 1]
        and TABLE_SEP.match(lines[i + 1]) is not None
    )


def starts_block(lines, i):
    line = lines[i]
    return bool(
        FENCE.match(line) or HEADING.match(line) or HR.match(line)
        or QUOTE.match(line) or ITEM.match(line) or is_table(lines, i)
    )


def heading_id(ctx, text):
    base = slugify(text)
    hid, n = base, 2
    while hid in ctx["ids"]:
        hid = f"{base}-{n}"
        n += 1
    ctx["ids"].add(hid)
    return hid


def parse_list(ctx, lines, i):
    first = ITEM.match(lines[i])
    indent = len(first.group(1))
    ordered = first.group(2)[0].isdigit()
    block = {"type": "list", "ordered": ordered}
    if ordered:
        block["start"] = int(first.group(2)[:-1])
    items = []

    def sibling(line):
        m = ITEM.match(line)
        return (
            m is not None and not HR.match(line)
            and abs(len(m.group(1)) - indent) <= 1
            and m.group(2)[0].isdigit() == ordered
        )

    while i < len(lines) and sibling(lines[i]):
        m = ITEM.match(lines[i])
        body_indent = m.start(3)
        text = [m.group(3).strip()]
        i += 1
        while i < len(lines) and lines[i].strip() and not starts_block(lines, i):
            text.append(lines[i].strip())
            i += 1
        item = {"spans": inline(ctx, " ".join(text))}
        nested = []
        while i < len(lines):
            line = lines[i]
            lead = len(line) - len(line.lstrip(" "))
            if not line.strip():
                j = i
                while j < len(lines) and not lines[j].strip():
                    j += 1
                if j < len(lines) and len(lines[j]) - len(lines[j].lstrip(" ")) >= body_indent:
                    nested.append("")
                    i = j
                    continue
                break
            if lead >= body_indent or (lead > indent + 1 and ITEM.match(line)):
                nested.append(line[min(lead, body_indent):])
                i += 1
                continue
            break
        if nested:
            item["blocks"] = parse_blocks(ctx, nested)
        items.append(item)
        j = i
        while j < len(lines) and not lines[j].strip():
            j += 1
        if j < len(lines) and sibling(lines[j]):
            i = j
        else:
            break
    block["items"] = items
    return block, i


def parse_blocks(ctx, lines):
    blocks = []
    i = 0
    while i < len(lines):
        line = lines[i]
        if not line.strip():
            i += 1
            continue
        m = FENCE.match(line)
        if m:
            fence, lang = m.group(1), m.group(2)
            i += 1
            body = []
            while i < len(lines) and not re.match(
                r"^ {0,3}" + re.escape(fence[0]) + "{" + str(len(fence)) + r",}\s*$", lines[i]
            ):
                body.append(lines[i])
                i += 1
            if i >= len(lines):
                raise DocError(f"{ctx['file']}: unclosed code fence")
            i += 1
            blocks.append({"type": "code", "lang": lang, "text": "\n".join(body)})
            continue
        m = HEADING.match(line)
        if m:
            spans = inline(ctx, m.group(2))
            text = plain(spans)
            hid = heading_id(ctx, text)
            level = len(m.group(1))
            ctx["toc"].append({"id": hid, "level": level, "text": text})
            blocks.append({"type": "heading", "level": level, "id": hid, "text": text, "spans": spans})
            i += 1
            continue
        if HR.match(line):
            blocks.append({"type": "hr"})
            i += 1
            continue
        if QUOTE.match(line):
            body = []
            while i < len(lines) and QUOTE.match(lines[i]):
                body.append(QUOTE.match(lines[i]).group(1))
                i += 1
            blocks.append({"type": "blockquote", "blocks": parse_blocks(ctx, body)})
            continue
        if is_table(lines, i):
            head = cells(line)
            align = []
            for c in cells(lines[i + 1]):
                left, right = c.startswith(":"), c.endswith(":")
                align.append("center" if left and right else "right" if right else "left")
            if len(align) != len(head):
                raise DocError(f"{ctx['file']}: table header and separator differ: {line}")
            i += 2
            rows = []
            while i < len(lines) and lines[i].strip() and "|" in lines[i]:
                row = cells(lines[i])
                if len(row) > len(head):
                    raise DocError(f"{ctx['file']}: table row has too many cells: {lines[i]}")
                row += [""] * (len(head) - len(row))
                rows.append([inline(ctx, c) for c in row])
                i += 1
            blocks.append({
                "type": "table",
                "align": align,
                "headers": [inline(ctx, c) for c in head],
                "rows": rows,
            })
            continue
        if ITEM.match(line):
            block, i = parse_list(ctx, lines, i)
            blocks.append(block)
            continue
        para = [line.strip()]
        i += 1
        while i < len(lines) and lines[i].strip() and not starts_block(lines, i):
            para.append(lines[i].strip())
            i += 1
        blocks.append({"type": "paragraph", "spans": inline(ctx, " ".join(para))})
    return blocks


def build():
    guides, ctxs = [], {}
    for slug, group, title in GUIDES:
        path = src_dir / f"{slug}.md"
        rel = f"{SRC_REL}/{slug}.md"
        if not path.is_file():
            raise DocError(f"missing {rel}")
        ctx = {"file": rel, "slug": slug, "ids": set(), "toc": [], "links": []}
        lines = path.read_text(encoding="utf-8").replace("\r\n", "\n").split("\n")
        blocks = parse_blocks(ctx, lines)
        if not blocks:
            raise DocError(f"{rel}: empty guide")
        ctxs[slug] = ctx
        guides.append({
            "slug": slug,
            "group": group,
            "title": title,
            "source": rel,
            "source_url": f"{REPO}/blob/main/{rel}",
            "toc": [t for t in ctx["toc"] if t["level"] in (2, 3)],
            "blocks": blocks,
        })
    for ctx in ctxs.values():
        for link in ctx["links"]:
            anchor = link.get("anchor")
            if anchor and anchor not in ctxs[link["doc"]]["ids"]:
                raise DocError(f"{ctx['file']}: no heading '{anchor}' in {link['doc']}.md")
    groups = []
    for _, group, _ in GUIDES:
        if group not in groups:
            groups.append(group)
    return {
        "version": 1,
        "title": "Open Operating Manual",
        "source": SRC_REL,
        "source_url": f"{REPO}/tree/main/{SRC_REL}",
        "groups": groups,
        "guides": guides,
    }


try:
    data = build()
except DocError as err:
    print(f"error: {err}", file=sys.stderr)
    sys.exit(1)

rendered = json.dumps(data, sort_keys=False, indent=2, ensure_ascii=False) + "\n"
count = len(data["guides"])
sections = sum(len(g["toc"]) for g in data["guides"])

if check:
    if not out_path.exists():
        print("error: site/docs.json missing; run ./tools/sync-docs-site.sh", file=sys.stderr)
        sys.exit(1)
    if out_path.read_bytes() != rendered.encode("utf-8"):
        print(f"error: site/docs.json is stale vs {SRC_REL}/*.md; run ./tools/sync-docs-site.sh", file=sys.stderr)
        sys.exit(1)
    print(f"Docs site sync OK - site/docs.json matches {SRC_REL} ({count} guides, {sections} sections)")
    sys.exit(0)

out_path.write_bytes(rendered.encode("utf-8"))
print(f"wrote site/docs.json ({count} guides, {sections} sections)")
ENDPYTHON
