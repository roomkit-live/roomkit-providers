"""The Markdown texts the Telegram render cases are captured on.

Three sets, each case a name and a text:

- ``HANDWRITTEN``: one or a few cases per thing telegramify-markdown
  renders (headings, emphasis, lists, tasks, code, tables, quotes, links,
  images, custom emoji, spoilers, math, LaTeX, HTML, rules, line endings,
  splitting, files), and the edges its code reads (an escaped spoiler, a
  price, a single tilde, an unbalanced brace).
- ``latex_cases()``: every command of its LaTeX tables, a few to a case,
  each style over every character it maps, and the environments.
- ``generated_cases()``: documents put together at random from fragments of
  the above kinds, from a fixed seed, so that the same file is written
  each time.
"""

from __future__ import annotations

import random

from telegramify_markdown.latex_escape.const import (
    COMBINING,
    FRAC_MAP,
    LATEX_STYLES,
    LATEX_SYMBOLS,
    NOT_MAP,
)

LONG_CODE = "\n".join(f"line_{n} = {n}" for n in range(45))
FORTY_LINES = "\n".join(f"x{n}" for n in range(40))
THIRTY_NINE_LINES = "\n".join(f"x{n}" for n in range(39))
LONG_PARAGRAPH = " ".join(f"word{n}" for n in range(1200))
LONG_LINES = "\n".join(f"Line {n}: " + "lorem ipsum " * 8 for n in range(120))
ASTRAL = "\U0001f600"

HANDWRITTEN: list[tuple[str, str]] = [
    ("empty", ""),
    ("blank", "   \n\n  "),
    ("plain", "Hello, world."),
    ("headings", "# One\n## Two\n### Three\n#### Four\n##### Five\n###### Six"),
    ("heading_then_paragraph", "# Title\n\nSome text."),
    ("heading_inline", "## A **bold** and `code` heading"),
    ("emphasis", "*it* _it_ **b** __b__ ***bi*** ~~s~~"),
    ("nested_emphasis", "**bold *and italic* end**"),
    ("single_tilde", "about ~5 minutes and ~10 more"),
    ("double_tilde", "~~struck~~ and ~one~"),
    ("price", "$10.49 (~$11.20) each"),
    ("inline_math", "Euler: $e^{i\\pi} + 1 = 0$ done"),
    ("inline_math_plain", "$x+y$ is math"),
    ("display_math", "Before\n\n$$\\frac{a}{b} = \\sqrt{x}$$\n\nAfter"),
    ("latex_brackets", "Area \\(\\pi r^2 \\cdot 2\\) and \\[\\sum_{i=1}^{n} x_i\\]"),
    ("latex_short", "\\(a\\) stays"),
    ("latex_no_symbol", "\\(abcdefg\\) stays as written"),
    ("latex_across_blank", "\\(\\alpha\n\n\\beta\\)"),
    ("code_inline", "Use `pip install x` now"),
    ("code_block", "```python\nprint('hi')\n```"),
    ("code_block_lang_comma", "```python,linenos\nx = 1\n```"),
    ("code_block_no_lang", "```\nplain\n```"),
    ("code_block_indented", "Text\n\n    indented code\n    more\n\nAfter"),
    ("code_block_empty", "```\n```"),
    ("code_block_mermaid", "```mermaid\ngraph TD; A-->B\n```"),
    ("code_block_39_lines", f"```python\n{THIRTY_NINE_LINES}\n```"),
    ("code_block_40_lines", f"Intro\n\n```python\n{FORTY_LINES}\n```\n\nOutro"),
    ("code_block_long_named", f"```python\n# app.py\n{LONG_CODE}\n```"),
    ("code_block_long_other_ext", f"```rust\n// main.py\n{LONG_CODE}\n```"),
    ("code_block_long_unknown_lang", f"```cobol\n{LONG_CODE}\n```"),
    ("code_block_long_long_name", f"```python\n# a_very_long_file_name_here.py\n{LONG_CODE}\n```"),
    ("two_long_blocks", f"A\n\n```js\n{LONG_CODE}\n```\n\nB\n\n```\n{LONG_CODE}\n```\n\nC"),
    ("long_mermaid", f"```mermaid\n{LONG_CODE}\n```"),
    ("unordered_list", "- one\n- two\n- three"),
    ("ordered_list", "1. one\n2. two\n3. three"),
    ("ordered_from_seven", "7. seven\n8. eight"),
    ("nested_list", "- a\n  - b\n    - c\n- d"),
    ("mixed_list", "1. a\n   - b\n   - c\n2. d"),
    ("loose_list", "- a\n\n- b\n\n  more b\n- c"),
    ("task_list", "- [x] done\n- [ ] todo\n  - [x] nested"),
    ("list_then_paragraph", "- a\n- b\n\nParagraph"),
    ("list_after_blank_lines", "Text\n\n\n- a"),
    ("table", "| a | b |\n|---|---|\n| 1 | 2 |\n| long cell | x |"),
    ("table_alignment", "| l | c | r |\n|:--|:-:|--:|\n| 1 | 2 | 3 |"),
    ("table_inline", "| **b** | `c` | [l](http://x) |\n|---|---|---|\n| ![i](u) | $m$ | ~~s~~ |"),
    ("table_ragged", "| a | b | c |\n|---|---|---|\n| 1 |\n| 1 | 2 | 3 |"),
    ("table_unicode", f"| name | {ASTRAL} |\n|---|---|\n| caf\u00e9 | \u4e2d\u6587 |"),
    ("table_header_only", "| a | b |\n|---|---|"),
    ("table_soft_break", "| a |\n|---|\n| b<br>c |"),
    ("blockquote", "> quoted\n> text"),
    ("blockquote_nested", "> outer\n>> inner\n> back"),
    ("blockquote_long", "> " + "long quote " * 30),
    ("blockquote_list", "> - a\n> - [x] b"),
    ("rule", "Above\n\n---\n\nBelow"),
    ("rules_only", "***\n\n___"),
    ("link", "[RoomKit](https://example.com/a?b=c)"),
    ("link_empty_url", "[nothing]()"),
    ("link_autolink", "<https://example.com> and https://plain.example"),
    ("link_reference", "[ref][1]\n\n[1]: https://example.com \"Title\""),
    ("link_in_bold", "**[bold link](http://x)**"),
    ("image", "![alt text](https://example.com/i.png)"),
    ("image_empty_url", "![alt]()"),
    ("image_in_link", "[![img](http://i)](http://l)"),
    ("custom_emoji", "![\U0001f44d](tg://emoji?id=5368324170671202286)"),
    ("custom_emoji_link", "[\u2b50](tg://emoji?id=5368324170671202286)"),
    ("custom_emoji_short_id", "[x](tg://emoji?id=123)"),
    ("spoiler", "This is ||hidden|| text"),
    ("spoiler_escaped", "Not \\||a spoiler|| here"),
    ("spoiler_in_code", "`||code||` and ||real||"),
    ("spoiler_multiline", "||first\nsecond||"),
    ("spoiler_edges", "||\nedge\n||"),
    ("spoiler_quote_edges", "> ||\n> quoted\n> ||"),
    ("spoiler_empty_body", "||\n||"),
    ("spoiler_unclosed", "||open only"),
    ("spoiler_pipes", "|||x||| and ||||"),
    ("inline_html", "a <b>bold</b> <tg-spoiler>s</tg-spoiler> <TG-SPOILER>u</TG-SPOILER>"),
    ("html_block", "<div>\nblock\n</div>\n\nafter"),
    ("hard_break", "line one  \nline two\\\nline three"),
    ("soft_break", "line one\nline two"),
    ("crlf", "# T\r\n\r\npara\r\n\r\n\r\n- a\r\n- b\r\n"),
    ("cr_only", "a\r\rb"),
    ("blank_lines_kept", "one\n\n\n\ntwo"),
    ("astral_offsets", f"{ASTRAL} **bold** {ASTRAL} `code`"),
    ("escapes", "\\*not italic\\* and \\`not code\\`"),
    ("footnote_like", "Text[^1]\n\n[^1]: note"),
    ("entities_numeric", "&amp; &lt; &#x1F600; &copy;"),
    ("long_paragraph", LONG_PARAGRAPH),
    ("long_lines", LONG_LINES),
    ("long_bold", "**" + "bold " * 1000 + "**"),
    ("long_astral", ASTRAL * 2100),
    ("long_code_inline_split", "`" + "c" * 5000 + "`"),
    ("long_with_file", LONG_LINES + f"\n\n```python\n{LONG_CODE}\n```\n\n" + LONG_LINES),
    ("whitespace_parts", "\n" * 4000 + "x"),
    ("unbalanced_latex", "\\(\\frac{a}{b \\)"),
    ("latex_env", "$$\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}$$"),
    ("latex_cases", "$$f(x) = \\begin{cases} x & x > 0 \\\\ -x & x \\leq 0 \\end{cases}$$"),
    ("latex_mixed_fraction", "$$3\\frac{1}{2} + x_\\frac{1}{2}$$"),
    ("latex_text", "\\(\\text{speed} = \\frac{d}{t} \\cdot 1\\)"),
    ("latex_deep", "\\(" + "{" * 60 + "\\alpha" + "}" * 60 + "\\)"),
    ("latex_very_deep", "\\(" + "\\sqrt{" * 400 + "x" + "}" * 400 + "\\)"),
]

# Fragments of LaTeX whose conversion is read through a math span.
LATEX_FRAGMENTS = [
    "\\frac{1}{2}", "\\frac{a+b}{c}", "\\frac{}{}", "\\frac{1}{10}", "\\frac x y",
    "\\sqrt{x}", "\\sqrt[3]{8}", "\\sqrt[4]{16}", "\\sqrt[n]{x}", "\\sqrt[2]{y}", "\\sqrt[ab]{z}",
    "x^2", "x_i", "x^{n+1}", "x_{i,j}", "e^{i\\pi}", "a^{\\alpha}", "b_\\beta", "c^{xyz}",
    "d_{q}", "f^{}", "g_{ }", "\\lim_{x \\to 0}", "\\sum_{i=1}^{n}", "\\int_0^\\infty",
    "\\not=", "\\not\\in", "\\not\\exists", "\\not a", "\\not", "\\not\\subset",
    "\\left( x \\right)", "\\left\\{ x \\right\\}", "\\left. x \\right|", "\\left\\langle x\\right\\rangle",
    "\\binom{n}{k}", "\\tbinom{a}{b}", "\\boxed{x}", "a \\pmod{p}", "\\phantom{abc}",
    "\\phantom{}", "\\overset{!}{=}", "\\overset{n}{=}", "\\underset{x}{\\min}",
    "\\underset{a b}{c}", "\\stackrel{def}{=}", "\\substack{i=1 \\\\ j=2}", "\\color{red}{x}",
    "\\cancel{x}", "\\bcancel{ab}", "\\overbrace{abc}", "\\underbrace{abc}",
    "\\xrightarrow{f}", "\\xleftarrow{}", "\\text{if } x", "\\operatorname{sin} x",
    "\\mathrm{d}x", "\\unknowncommand{x}", "\\\\", "\\", "a \\, b \\; c \\quad d",
    "x\n\ny", "\\hat{a}\\bar{b}\\vec{v}\\dot{x}\\ddot{y}", "\\hat{}", "\\hat a", "\\hat{ab}",
    "\\overline{xy}", "\\underline{xy}", "\\k{a}", "\\c{c}", "3\\frac{1}{4}", "x^\\frac{1}{2}",
    "\\begin{matrix} 1 & 2 \\\\ 3 & 4 \\end{matrix}",
    "\\begin{bmatrix} a \\\\ b \\end{bmatrix}",
    "\\begin{Bmatrix} a \\end{Bmatrix}",
    "\\begin{vmatrix} a & b \\\\ c & d \\end{vmatrix}",
    "\\begin{Vmatrix} a \\end{Vmatrix}",
    "\\begin{smallmatrix} a & b \\\\ c & d \\end{smallmatrix}",
    "\\begin{cases} 1 \\\\ 2 \\\\ 3 \\end{cases}",
    "\\begin{cases} a & b \\end{cases}",
    "\\begin{cases} \\end{cases}",
    "\\begin{align} a &= b \\\\ c &= d \\end{align}",
    "\\begin{aligned} x \\end{aligned}",
    "\\begin{array}{cc} 1 & 2 \\\\ 3 & 4 \\end{array}",
    "\\begin{array} 1 & 2 \\end{array}",
    "\\begin{unknown} \\alpha \\end{unknown}",
    "\\begin{pmatrix} a & b",
    "\\begin{equation*} E = mc^2 \\end{equation*}",
    "\\end{x}",
    "{a{b{c}}}", "{unclosed", "}", "a_", "a^", "_{", "\\sqrt[", "\\frac{a",
]


def chunks(items: list[str], size: int) -> list[list[str]]:
    return [items[at : at + size] for at in range(0, len(items), size)]


def latex_cases() -> list[tuple[str, str]]:
    """Every command of the tables, a few to a case, in both math forms."""
    cases: list[tuple[str, str]] = []
    symbols = sorted(LATEX_SYMBOLS)
    for index, group in enumerate(chunks(symbols, 12)):
        body = " ".join(f"{key} x" for key in group)
        cases.append((f"latex_symbols_{index:02d}_inline", f"\\({body}\\)"))
        cases.append((f"latex_symbols_{index:02d}_display", f"$${body}$$"))
    for index, group in enumerate(chunks(sorted(COMBINING), 8)):
        body = " ".join(f"{command}{{ab}} {command}{{ }} {command}{{x\u0301y}}" for command in group)
        cases.append((f"latex_combining_{index:02d}", f"$${body}$$"))
    for command, table in sorted(LATEX_STYLES.items()):
        characters = "".join(sorted(table)) or "abcXYZ019"
        cases.append((f"latex_style_{command[1:]}", f"$${command}{{{characters} ?}}$$"))
    for negated in sorted(NOT_MAP):
        cases.append((f"latex_not_{ord(negated):x}", f"$$\\not {negated} \\not{negated}$$"))
    for (n, d), _ in sorted(FRAC_MAP.items()):
        cases.append((f"latex_frac_{n}_{d}", f"$$\\frac{{{n}}}{{{d}}} \\frac{{ {n} }}{{{d} }}$$"))
    for index, group in enumerate(chunks(LATEX_FRAGMENTS, 3)):
        joined = " ; ".join(group)
        cases.append((f"latex_fragments_{index:02d}_display", f"$${joined}$$"))
        cases.append((f"latex_fragments_{index:02d}_inline", f"Inline ${joined}$ text"))
        cases.append((f"latex_fragments_{index:02d}_brackets", f"\\[{joined} \\cdot\\]"))
    return cases


# Fragments the generated documents are put together from.
INLINE = [
    "plain words", "**bold**", "*italic*", "_italic_", "~~struck~~", "~tilde~", "`code`",
    "[link](https://example.com)", "![img](https://example.com/i.png)", "||spoiler||",
    "$x^2$", "$5 and $6", "\\(\\alpha + \\beta\\)", "<b>html</b>", "<tg-spoiler>s</tg-spoiler>",
    ASTRAL, "caf\u00e9", "\u4e2d\u6587", "&amp;", "\\*escaped\\*", "a  \nb", "***both***",
    "**nested *inner* bold**", "[**bold link**](http://x)", "[](http://empty)",
    "![\u2b50](tg://emoji?id=5368324170671202286)", "trailing \\", "x | y", "100%",
]

BLOCKS = [
    lambda r: f"# {r.choice(INLINE)}",
    lambda r: f"## {r.choice(INLINE)}",
    lambda r: f"### {r.choice(INLINE)}",
    lambda r: f"#### {r.choice(INLINE)}",
    lambda r: f"###### {r.choice(INLINE)}",
    lambda r: " ".join(r.choice(INLINE) for _ in range(r.randint(1, 6))),
    lambda r: "\n".join(f"- {r.choice(INLINE)}" for _ in range(r.randint(1, 4))),
    lambda r: "\n".join(f"{n + 1}. {r.choice(INLINE)}" for n in range(r.randint(1, 4))),
    lambda r: f"- [x] {r.choice(INLINE)}\n- [ ] {r.choice(INLINE)}",
    lambda r: f"- {r.choice(INLINE)}\n  - {r.choice(INLINE)}\n    1. {r.choice(INLINE)}",
    lambda r: f"> {r.choice(INLINE)}\n> {r.choice(INLINE)}",
    lambda r: f"> {r.choice(INLINE)}\n>\n> > {r.choice(INLINE)}",
    lambda r: f"```{r.choice(['', 'python', 'js', 'mermaid', 'go,x'])}\n"
    + "\n".join(f"code {n}" for n in range(r.choice([1, 3, 39, 40, 41, 60])))
    + "\n```",
    lambda r: "    indented\n    code",
    lambda r: "| h1 | h2 |\n|---|---|\n"
    + "\n".join(f"| {r.choice(INLINE)} | {r.choice(INLINE)} |" for _ in range(r.randint(1, 3))),
    lambda r: "---",
    lambda r: f"$$\n{r.choice(LATEX_FRAGMENTS)}\n$$",
    lambda r: f"\\[{r.choice(LATEX_FRAGMENTS)}\\]",
    lambda r: f"<div>{r.choice(INLINE)}</div>",
    lambda r: f"||{r.choice(INLINE)}\n{r.choice(INLINE)}||",
]

SEPARATORS = ["\n\n", "\n\n\n", "\n", "\r\n\r\n", "\n\n> \n"]


def generated_cases(count: int = 400, seed: int = 2304) -> list[tuple[str, str]]:
    """``count`` documents put together from the fragments above."""
    rng = random.Random(seed)
    cases = []
    for index in range(count):
        blocks = [rng.choice(BLOCKS)(rng) for _ in range(rng.randint(1, 8))]
        text = blocks[0]
        for block in blocks[1:]:
            text += rng.choice(SEPARATORS) + block
        if index % 50 == 7:
            text = (text + "\n\n") * 40
        cases.append((f"generated_{index:03d}", text))
    return cases


# What the rich path (``telegramify_rich``) reads that the cases above do
# not: footnotes, which only it parses, HTML, images and links of every
# form, list numbering, table alignment, and texts past one Rich Message's
# limits (32,768 bytes, 500 blocks), which it splits.
RICH: list[tuple[str, str]] = [
    ("rich_footnotes", "A note[^1] and another[^n].\n\n[^1]: The note.\n[^n]: A **bold** note."),
    ("rich_footnote_undefined", "A reference[^x] with no definition."),
    ("rich_footnote_in_list", "- item[^a]\n\n[^a]: Said > \"so\"."),
    ("rich_html_block", "<div>\nblock **html**\n</div>\n\nAfter"),
    ("rich_inline_html", "a <b>b</b> <tg-spoiler>s</tg-spoiler> <TG-SPOILER> up </tg-spoiler>"),
    ("rich_spoiler_unclosed", "open <tg-spoiler>never closed"),
    ("rich_spoiler_stray_close", "a </tg-spoiler> b"),
    ("rich_image_titled", '![alt *x*](https://example.com/i.png "A \\"title\\"")'),
    ("rich_image_relative", "![alt](images/x.png)"),
    ("rich_image_relative_no_alt", "![](images/x.png)"),
    ("rich_image_no_url", "![alt]()"),
    ("rich_image_code_alt", "![`code` alt\nnext](https://example.com/i.png)"),
    ("rich_link_no_url", "[text]() after"),
    ("rich_link_emoji", "[⭐](tg://emoji?id=5368324170671202286) star"),
    ("rich_link_bad_emoji", "[x](tg://emoji?id=abc) and [y](tg://emoji?id=)"),
    ("rich_link_quoted", '[x](https://example.com/?a=1&b="2"<3>)'),
    ("rich_ordered_start", "3. three\n4. four"),
    ("rich_ordered_zero", "0. zero\n1. one"),
    ("rich_ordered_nested", "1. one\n   1. inner\n   2. inner\n2. two"),
    ("rich_table_aligned", "| l | c | r | n |\n|:--|:-:|--:|---|\n| 1 | 2 | 3 | 4 |"),
    ("rich_table_ragged", "| a | b |\n|---|---|\n| 1 |\n| 1 | 2 | 3 |"),
    ("rich_table_inline", "| **b** | `c` |\n|---|---|\n| [l](http://x) | ~~s~~ |"),
    ("rich_code_math", "```math\nx^2 < y\n```"),
    ("rich_code_lang_quoted", '```a"b<c\ncode\n```'),
    ("rich_quote_list", "> - a\n> - b\n>\n> text"),
    ("rich_setext", "Title\n=====\n\nSub\n---"),
    ("rich_breaks", "line one  \nline two\\\nthree\nfour"),
    ("rich_rules", "a\n\n***\n\nb\n\n___"),
    ("rich_escapes", "5 < 6 & 7 > 3 \"quoted\" 'single' &amp; &copy;"),
    ("rich_tasks", "- [x] done\n- [ ] todo\n  - [x] inner"),
    ("rich_math_inline_escape", "$a<b$ and $$c>d$$"),
    ("rich_display_math_block", "$$\na < b\n$$"),
    ("rich_empty_items", "-\n- \n- x"),
    ("rich_deep_quote", "> " * 20 + "deep"),
    ("rich_deep_list", "\n".join("  " * depth + "- level" for depth in range(20))),
    ("rich_definition_like", "Term\n: definition"),
    ("rich_heading_closed", "## Closed ##\n\n#Not a heading"),
    # A spoiler a heading leaves open is closed with the heading.
    ("rich_heading_spoiler_open", "# ||secret\n\nafter||"),
    ("rich_setext_spoiler_open", "Setext ||a\n===\n\nb||"),
    # A language that leaves a code block's text no byte under the splits'
    # 64-byte budget: the block is sent whole.
    ("rich_code_language_leaves_no_byte", "```" + "l" * 22 + "\ncode\n```"),
]

# Texts past a Rich Message's limits: each is split as Telegram receives it.
# Only the rich path is captured on them (``rich_only_cases``).
RICH_LIMITS: list[tuple[str, str]] = [
    ("rich_limit_paragraph", " ".join(f"word{n}" for n in range(4000))),
    ("rich_limit_formatted", " ".join(f"**b{n}** *i{n}* `c{n}`" for n in range(1500))),
    ("rich_limit_one_word", "x" * 33000),
    ("rich_limit_link", "[" + " ".join(f"w{n}" for n in range(6000)) + "](https://example.com)"),
    ("rich_limit_blocks", "\n\n".join(f"p{n}" for n in range(620))),
    ("rich_limit_code", "```python\n" + "\n".join(f"x_{n} = '<{n}>'" for n in range(2500)) + "\n```"),
    ("rich_limit_list", "\n".join(f"- item {n} & more" for n in range(2200))),
    ("rich_limit_ordered", "\n".join(f"{n + 7}. item {n}" for n in range(2600))),
    ("rich_limit_quote", "\n>\n".join(f"> paragraph {n} of a long quote" for n in range(1200))),
    ("rich_limit_table", "| a | b |\n|---|---|\n" + "\n".join(f"| {n} | v{n} |" for n in range(1800))),
    ("rich_limit_math", "$$\n" + " + ".join(f"x_{n}" for n in range(6000)) + "\n$$"),
    ("rich_limit_language", "```" + "l" * 33000 + "\ncode\n```"),
]


def all_cases() -> list[tuple[str, str]]:
    cases = HANDWRITTEN + latex_cases() + generated_cases() + RICH
    names = [name for name, _ in cases + RICH_LIMITS]
    assert len(names) == len(set(names)), "case names are unique"
    return cases


def rich_only_cases() -> list[tuple[str, str]]:
    """The texts only the rich path is captured on: those past its limits."""
    return RICH_LIMITS


# Byte and block budgets far below Telegram's, which the binning and the
# splitting of the rich path are also captured under: every way a block is
# cut shows on texts a few lines long.
SPLIT_LIMITS: list[tuple[int, int]] = [(16, 500), (40, 3), (64, 500), (120, 2), (300, 4)]


# The longest text the budgets above are tried on: a longer one only
# repeats, in many more parts, the cuts a short one shows.
SPLIT_TEXT_LENGTH = 400


def split_cases() -> list[tuple[str, str, int, int]]:
    """Each text of ``HANDWRITTEN`` and ``RICH`` and one generated text in
    eight, up to ``SPLIT_TEXT_LENGTH`` characters, under each budget of
    ``SPLIT_LIMITS``."""
    texts = HANDWRITTEN + RICH + generated_cases()[::8]
    return [
        (f"{name}@{bytes_}x{blocks}", text, bytes_, blocks)
        for name, text in texts
        if len(text) <= SPLIT_TEXT_LENGTH
        for bytes_, blocks in SPLIT_LIMITS
    ]
