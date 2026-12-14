#!/usr/bin/env python3
"""Write the hand-picked inputs of one bridged crate as `record --inputs` lines.

The generated cases of `parseDeepSeekToolCalls` never contain the markup the function exists
for (no test of the repository calls it: `record --from-tests` captured 0 calls), so a port that
skipped the whole parser passed them all. These inputs carry the dialects the source handles,
spelled as open-sse/translator/deepseekWebTools.js matches them.

Usage: python3 rust/testkit/inputs/deepseek-web-tools.py > rust/testkit/inputs/nr-translator-deepseek-web-tools.jsonl
"""
import json

TOOLS = [
    {
        "type": "function",
        "function": {
            "name": "get_weather",
            "description": "Get the weather of a city",
            "parameters": {
                "type": "object",
                "properties": {"city": {"type": "string"}},
                "required": ["city"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "add",
            "parameters": {
                "type": "object",
                "properties": {"a": {"type": "number"}, "b": {"type": "number"}},
            },
        },
    },
]

ENVELOPE = """<｜｜DSML｜｜calls>
<｜｜DSML｜｜invoke name="get_weather">
<｜｜DSML｜｜parameter name="city" string="true">Paris</｜｜DSML｜｜parameter>
</｜｜DSML｜｜invoke>
<｜｜DSML｜｜calls>"""

SLOPPY = (
    '<｜｜DSML｜｜invoke name="get_weather">'
    '<｜｜DSML｜｜parameter name="city" string="true">Paris<｜｜DSML｜｜parameter>'
    "<｜｜DSML｜｜invoke>"
)
SINGLE_PIPE = (
    '<|DSML|invoke name="add">'
    '<|DSML|parameter name="a" string="">2<|DSML|parameter>'
    '<|DSML|parameter name="b" string="">3<|DSML|parameter>'
    "<|DSML|invoke>"
)
ASCII_PIPE = (
    '<||DSML||invoke name="add">'
    '<||DSML||parameter name="a" string="true">2</||DSML||parameter>'
    '<||DSML||parameter name="b" string="true">3</||DSML||parameter>'
    "</||DSML||invoke>"
)
NATIVE_FULLWIDTH = (
    "<｜tool▁call▁begin｜>get_weather<｜tool▁argument▁begin｜>"
    '{"city":"Paris"}<｜tool▁argument▁end｜>'
)
NATIVE_ASCII = (
    "<|tool_call_begin|>add<|tool_call_argument_begin|>"
    '{"a":2,"b":3}<|tool_call_argument_end|>'
)
CANONICAL = '<tool>{"name":"get_weather","arguments":{"city":"Paris"}}</tool>'
TAGGED = (
    '<tool name="get_weather"><parameter name="city">Paris</parameter></tool>'
)
COLON = '<tool:get_weather>{"city":"Paris"}</tool:get_weather>'
BARE = '{"name":"get_weather","arguments":{"city":"Paris"}}'
FENCED = '```json\n{"name":"add","arguments":{"a":1,"b":2}}\n```'

TEXTS = [
    ENVELOPE,
    SLOPPY,
    SINGLE_PIPE,
    ASCII_PIPE,
    NATIVE_FULLWIDTH,
    NATIVE_ASCII,
    CANONICAL,
    TAGGED,
    COLON,
    BARE,
    FENCED,
    # prose around a call: what is left as content
    'Sure, checking now.\n' + SLOPPY + "\nThe weather is fine.",
    # two calls of different dialects in one reply
    CANONICAL + "\n" + SINGLE_PIPE,
    # the disclaimer behind an argument value that repeats it
    '<tool>{"name":"add","arguments":{"a":"This response is AI-generated, for reference only.",'
    '"b":1}}</tool>\n\nThis response is AI-generated, for reference only.',
    # a JSON body closed by DSML parameter tags (the hybrid shape)
    '<tool>{"name":"get_weather","arguments":{"city":"Paris"}</｜｜DSML｜｜parameter>',
    # nested wrapper: one call from the inner block
    '<tool><tool>{"name":"add","arguments":{"a":1,"b":2}}</tool></tool>',
    # a name one letter off
    '<tool>{"name":"get_wether","arguments":{"city":"Paris"}}</tool>',
    # malformed and partial markup
    "<tool:",
    '<tool>{"name":',
    '<tool>{"name":"add","arguments":nope}</tool>',
    '<｜DSML｜invoke name="get_weather">',
    '<tool_call>{"name":"add","arguments":{"a":9,"b":8}}</tool_call>',
    "just a plain answer",
    "   ",
    "",
]

cases = []
for text in TEXTS:
    cases.append({"fn": "parseDeepSeekToolCalls", "args": [text, "call", TOOLS]})
# the default id seed (the argument omitted), no tools, other seeds, non-string text
for text in [ENVELOPE, CANONICAL, BARE, FENCED, NATIVE_ASCII]:
    cases.append({"fn": "parseDeepSeekToolCalls", "args": [text]})
    cases.append({"fn": "parseDeepSeekToolCalls", "args": [text, "call", []]})
    cases.append({"fn": "parseDeepSeekToolCalls", "args": [text, "seed", TOOLS]})
for text in [None, 5, {"a": "b"}, ["<tool>{}</tool>"]]:
    cases.append({"fn": "parseDeepSeekToolCalls", "args": [text, "call", TOOLS]})
cases.append({"fn": "parseDeepSeekToolCalls", "args": [CANONICAL, "call", {"not": "an array"}]})

for case in cases:
    print(json.dumps(case, ensure_ascii=False))
