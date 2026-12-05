#!/usr/bin/env python3
"""Seeded fixture generator for the Drift C++ <-> Rust A/B parity harness.

Usage:
    gen_cases.py cases <out_dir> <n_seeds>   # one case_<seed>.json per seed
    gen_cases.py bench <out_dir>             # the fixed benchmark workload

Each case holds raw YouTube-Music-shaped documents (base64, so malformed bytes,
duplicate keys and lone surrogate escapes survive the trip), song titles for
songKey, links for isLink/linkId, genre catalogs to merge and a queue script.
Everything is derived from random.Random(seed), so a seed always means the
same case.
"""
import base64
import json
import random
import struct
import sys
from pathlib import Path

# U+1FD3 (folds to U+0390 since Unicode 15.1, not in Qt 6.4) and other version drift is
# measured by the per-code-point Unicode table check instead of random titles.
TITLE_WORDS = [
    "Song", "Waka Waka", "Группа крови", "Кино", "ΑΣΤΡΑ", "Σοφία", "İstanbul",
    "Straße", "STRASSE", "Ꭰꭰ", "ǅemal", "ΐota", "Kelvin K", "café",
    "CAFÉ", "日本語", "😀 Emoji", "𐐀𐐨", "ﬁne", "Ⅻ", "µ", "μ", "ſoft", "ıi", "Iİ",
    "City Pop", "city pop", "Phonk", "lo-fi",
]
TAGS = ["(Official Video)", "[Lyrics]", "(Live)", "(feat. X)", "[HD]", "(Remix", "]", "(", "[a(b]c)",
        "(Official Video) [4K]", "（全角）"]
SPACES = [" ", "  ", "\t", " ", "　", " ", "​", "\x1f", "\n", " "]
CLOCKS = ["3:31", "1:02:03", "0:59", "", "abc", " 5", "+5", "-3", "3:", ":", "1:2:3:4", "45",
          "99999999:99999999", "2147483647:1", "4:45 ", "\v7", " 5", "00:07", "1.5"]
IDS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-"


def vid(r):
    return "".join(r.choice(IDS) for _ in range(11))


def title(r):
    parts = []
    if r.random() < 0.3:
        parts.append(r.choice(TITLE_WORDS) + " - ")
    parts.append(r.choice(TITLE_WORDS))
    for _ in range(r.choice([0, 0, 1, 2])):
        parts.append(r.choice(SPACES) + r.choice(TAGS))
    if r.random() < 0.3:
        parts.insert(r.randrange(len(parts) + 1), r.choice(SPACES))
    s = "".join(parts)
    return s.upper() if r.random() < 0.1 else s


def runs(r, text, split=True):
    if not split or len(text) < 2 or r.random() < 0.5:
        return {"runs": [{"text": text}]}
    cut = r.randrange(1, len(text))
    return {"runs": [{"text": text[:cut]}, {"text": text[cut:]}]}


def noise(r, depth=0):
    """Thumbnails, tracking params, accessibility: the bulk of a real response."""
    keys = ["thumbnail", "trackingParams", "accessibility", "menu", "badges", "zz", "Aa", "aA",
            "￿", "😀k", "é"]
    obj = {}
    for _ in range(r.randrange(1, 4)):
        k = r.choice(keys)
        if depth < 3 and r.random() < 0.4:
            obj[k] = noise(r, depth + 1)
        elif r.random() < 0.5:
            obj[k] = [{"url": "https://i.ytimg.com/vi/%s/hq.jpg" % vid(r), "width": 120, "height": 90}]
        else:
            obj[k] = "CAEQ" + vid(r) * 2
    return obj


def number(r, value):
    """A JSON number in one of the spellings both parsers must agree on."""
    pick = r.random()
    if pick < 0.6:
        return value
    return r.choice([value, float(value) + 0.5, -0.0, 0, 1e308, 9007199254740993, 4.9e-324,
                     2.2250738585072011e-308, 0.1, 123456789012345678901234567890, -7, "200",
                     None, True, 1.0000000000000002])


def radio_doc(r):
    items = []
    for _ in range(r.randrange(0, 12)):
        if r.random() < 0.1:
            items.append({"automixPreviewVideoRenderer": noise(r)})
            continue
        rend = {"videoId": vid(r) if r.random() > 0.05 else r.choice(["", 5, None]),
                "title": runs(r, title(r)) if r.random() > 0.05 else {"runs": []},
                "longBylineText": runs(r, r.choice(TITLE_WORDS) + r.choice(["", " • 1.3B views", " • ", " •x"])),
                "lengthText": runs(r, r.choice(CLOCKS), split=False)}
        rend.update(noise(r))
        if r.random() < 0.05:
            rend = r.choice(["str", 7, [rend]])
        items.append({"playlistPanelVideoRenderer": rend})
    return {"contents": {"singleColumnMusicWatchNextResultsRenderer": {"tabbedRenderer": {
        "watchNextTabbedResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
            "musicQueueRenderer": {"content": {"playlistPanelRenderer": {"contents": items}}},
            **noise(r)}}}]}}}}, "responseContext": noise(r)}


def flex(r, texts):
    return [{"musicResponsiveListItemFlexColumnRenderer": {"text": runs(r, t)}} for t in texts]


def search_doc(r):
    rows = []
    for _ in range(r.randrange(0, 10)):
        details = r.choice([
            "%s • %s • %s" % (r.choice(TITLE_WORDS), r.choice(TITLE_WORDS), r.choice(CLOCKS)),
            r.choice(TITLE_WORDS), " • ", "", "Song • X • 3", "a • b:c"])
        row = {"flexColumns": flex(r, [title(r), details][: r.choice([0, 1, 2, 2, 2])]),
               "playlistItemData": {"videoId": vid(r)} if r.random() > 0.1 else {}}
        row.update(noise(r))
        rows.append({"musicResponsiveListItemRenderer": row})
    return {"contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
        "sectionListRenderer": {"contents": [{"musicShelfRenderer": {"contents": rows}}]}}}}]}}}


def genre_list(r, n):
    sections = ["Moods & moments", "Genres", "Жанры", "New"]
    return [{"title": r.choice(TITLE_WORDS + ["Pop", "POP", "Rock", "rock"]), "params": "p" + vid(r),
             "section": r.choice(sections), "query": r.choice(["", "q"]), "region": r.choice(["", "US"]),
             "playlist": r.choice(["", "PL" + vid(r)])} for _ in range(n)]


def genres_doc(r):
    grids = []
    for g in genre_list(r, r.randrange(0, 15)):
        grids.append(g)
    by_section = {}
    for g in grids:
        by_section.setdefault(g["section"], []).append(g)
    out = []
    for section, gs in by_section.items():
        buttons = [{"musicNavigationButtonRenderer": {
            "buttonText": runs(r, g["title"]) if r.random() > 0.05 else {},
            "clickCommand": {"browseEndpoint": {"params": g["params"] if r.random() > 0.05 else ""}},
            **noise(r)}} for g in gs]
        out.append({"gridRenderer": {"header": {"gridHeaderRenderer": {"title": runs(r, section)}},
                                     "items": buttons}})
    return {"contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
        "sectionListRenderer": {"contents": out}}}}]}}}


def browse(page):
    return {"browseEndpoint": {"browseId": page}}


def playlists_doc(r):
    pages = ["VL" + "PL" + vid(r) for _ in range(5)] + ["VL", "MPREb_" + vid(r), "UC" + vid(r), ""]
    cards, rows = [], []
    for _ in range(r.randrange(0, 8)):
        page = r.choice(pages)
        card = {"title": runs(r, title(r)), "subtitle": runs(r, "Playlist • YouTube Music")}
        if r.random() < 0.5:
            card["navigationEndpoint"] = browse(page)
        else:
            card["title"] = {"runs": [{"text": title(r), "navigationEndpoint": browse(page)}]}
        cards.append({"musicTwoRowItemRenderer": card})
    for _ in range(r.randrange(0, 8)):
        details = r.choice(["Playlist • Phonk Wave • 1.2M views", "Playlist", "Album • X", " • a •  • b",
                            "Playlist •  • x", "playlist • x"])
        rows.append({"musicResponsiveListItemRenderer": {
            "navigationEndpoint": browse(r.choice(pages)), "flexColumns": flex(r, [title(r), details])}})
    return {"contents": [{"gridRenderer": {"items": cards}}, {"musicShelfRenderer": {"contents": rows}},
                         noise(r)]}


def entries_doc(r):
    entries = []
    for _ in range(r.randrange(0, 12)):
        e = {"id": vid(r) if r.random() > 0.05 else "",
             "title": r.choice([title(r), title(r), "[Private video]", "[Deleted video]", "[", "]", "[x", ""]),
             "duration": number(r, r.randrange(30, 600))}
        if r.random() < 0.7:
            e["channel"] = r.choice([r.choice(TITLE_WORDS) + " - Topic", r.choice(TITLE_WORDS), "", None,
                                     "X - Topic - Topic", " - Topic"])
        if r.random() < 0.5:
            e["uploader"] = r.choice(TITLE_WORDS)
        entries.append(e)
    return {"entries": entries, "id": "PL" + vid(r), "_type": "playlist"}


MALFORMED = [b"", b"{", b"[1,2]", b"5", b"{} x", b'{"a":1,}', b"\xef\xbb\xbf{}", b'{"a":"\xff"}',
             b'{"a":01}', b"null", b'{"entries":[{"id":"x","title":"y"}]}  \n']


def encode(r, doc):
    raw = json.dumps(doc, ensure_ascii=r.random() < 0.5).encode("utf-8", "surrogatepass")
    roll = r.random()
    if roll < 0.08:
        raw = raw[: r.randrange(len(raw) + 1)]  # truncated
    elif roll < 0.14:
        # duplicate key: both parsers must keep the last one
        raw = raw.replace(b'"contents": ', b'"contents": {"dup": 1}, "contents": ', 1)
    elif roll < 0.20:
        raw = raw.replace(b'"text": "', b'"text": "\\ud83d', 1)  # lone high surrogate
    elif roll < 0.24:
        raw = raw.replace(b'"text": "', b'"text": "\\udc00x\\ud83d\\ude00', 1)
    elif roll < 0.28:
        raw = b"\xef\xbb\xbf" + raw  # UTF-8 BOM
    elif roll < 0.31:
        raw = b"[" * 200 + raw + b"]" * 200  # deeper than serde_json's default limit
    elif roll < 0.34:
        raw = r.choice(MALFORMED)
    return base64.b64encode(raw).decode()


def dbits(x):
    return "%016x" % struct.unpack("<Q", struct.pack("<d", float(x)))[0]


def track(r, pool=None):
    if pool and r.random() < 0.3:
        return dict(r.choice(pool))
    return {"id": vid(r), "title": title(r) if r.random() > 0.05 else "", "artist": r.choice(TITLE_WORDS),
            "duration": dbits(r.choice([0, 211, 59.5, 1e9])), "fromPlaylist": r.random() < 0.5}


def queue_script(r):
    seeds = [track(r) for _ in range(r.randrange(0, 7))]
    pool = list(seeds)
    current = r.choice(seeds) if seeds and r.random() < 0.3 else {"id": "zzzzzzzzzzz", "title": "now", "artist": "",
                                                                  "duration": dbits(0), "fromPlaylist": False}
    if r.random() < 0.5 and current["id"] != "zzzzzzzzzzz":
        current = dict(current, title="")  # an id-only drift:// start
    ops = []
    for _ in range(r.randrange(5, 40)):
        if seeds and r.random() < 0.35:
            ops.append({"op": "next_seed"})
            continue
        seed = r.choice(seeds) if seeds and r.random() < 0.8 else track(r)
        mix = []
        for _ in range(r.randrange(0, 15)):
            t = track(r, pool + mix)
            pool.append(t)
            mix.append(t)
        if r.random() < 0.4:
            mix.insert(r.randrange(len(mix) + 1), dict(seed))
        ops.append({"op": "add_radio", "seed": seed, "mix": mix})
    disliked = [t["id"] for t in pool if r.random() < 0.08]
    mode = r.choice(["playlist", "playlist", "genre", "chain"])
    return {"seeds": seeds, "mode": mode, "current": current, "disliked": disliked, "ops": ops}


LINKS = ["drift://play/abcdefghijk", "drift://play/abcdefghijk/", "DRIFT://PLAY/ABCDEFGHIJK", " drift://play/a_c-efghijk\n",
         "drift://play/abcdefghij", "drift://play/abcdefghijkl", "drift://play/ſſſſſſſſſſſ", "drift://play/Kaaaaaaaaaa",
         "drift://play/abcdefghijk//", "https://music.youtube.com/playlist?list=PL1", "  http://x", "list=", "hello",
         "drift://play/abc\ndefghijk", "　drift://play/abcdefghijk ", "ftp://list=x", "Https://x", "", "DRİFT://play/abcdefghijk", "drıft://play/abcdefghijk"]


def case(seed):
    r = random.Random(seed)
    makers = {"radio": radio_doc, "search": search_doc, "genres": genres_doc, "playlists": playlists_doc,
              "genre_playlists": playlists_doc, "entries": entries_doc}
    docs = []
    for _ in range(r.randrange(4, 10)):
        kind = r.choice(list(makers))
        docs.append({"kind": kind, "b64": encode(r, makers[kind](r))})
    keys = [{"id": vid(r), "title": title(r) if r.random() > 0.1 else r.choice(["", " ", "(x)", "a - ", " - b"])}
            for _ in range(20)]
    links = [r.choice(LINKS) + (r.choice(SPACES) if r.random() < 0.2 else "") for _ in range(8)]
    merges = [{"catalog": genre_list(r, r.randrange(0, 8)), "genres": genre_list(r, r.randrange(0, 8)),
               "region": r.choice(["US", "", "RU"])} for _ in range(3)]
    return {"seed": seed, "docs": docs, "keys": keys, "links": links, "merges": merges, "queue": queue_script(r)}


def bench(out):
    """A fixed, realistic-size workload: what one session's worth of radio parsing looks like."""
    r = random.Random(20261205)
    out.mkdir(parents=True, exist_ok=True)

    def clean(doc_fn, n):
        while True:
            doc = doc_fn(r)
            if n(doc):
                return json.dumps(doc, ensure_ascii=False).encode()
    big = lambda fn, k: json.dumps({"parts": [fn(r) for _ in range(k)]}, ensure_ascii=False).encode()
    (out / "radio.json").write_bytes(big(radio_doc, 40))
    (out / "search.json").write_bytes(big(search_doc, 30))
    (out / "genres.json").write_bytes(big(genres_doc, 20))
    (out / "playlists.json").write_bytes(big(playlists_doc, 30))
    (out / "entries.json").write_bytes(json.dumps({"entries": sum((entries_doc(r)["entries"] for _ in range(150)), [])},
                                                  ensure_ascii=False).encode())
    script = {"seeds": [track(r) for _ in range(50)], "mixes": [[track(r) for _ in range(25)] for _ in range(200)]}
    (out / "queue.json").write_text(json.dumps(script))


if __name__ == "__main__":
    if sys.argv[1] == "cases":
        out = Path(sys.argv[2])
        out.mkdir(parents=True, exist_ok=True)
        for s in range(int(sys.argv[3])):
            (out / ("case_%04d.json" % s)).write_text(json.dumps(case(s), ensure_ascii=True))
    elif sys.argv[1] == "bench":
        bench(Path(sys.argv[2]))
