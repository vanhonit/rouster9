#!/usr/bin/env python3
"""Write the hand-picked inputs of three bridged crates as `record --inputs` lines.

The generated cases of these crates never reach the functions' own branches (the recorder
prints what it ran: `rust/testkit/coverage-of-ported.py <crate> --list`), and no test of the
repository calls them. These inputs carry the shapes the sources handle.

Usage (from the repository root):
  python3 rust/testkit/inputs/thin-recordings.py nr-formats-responses-api > rust/testkit/inputs/nr-formats-responses-api.jsonl
  python3 rust/testkit/inputs/thin-recordings.py nr-translator-deepseek-web-tool-binding > ...
  python3 rust/testkit/inputs/thin-recordings.py nr-translator-web-tools > ...
"""
import json
import sys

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
                "additionalProperties": False,
            },
        },
    },
    {"type": "function", "function": {"name": "noargs", "parameters": {"type": "object", "properties": {}}}},
    {"type": "function", "function": {"name": "noschema"}},
]


def responses_api():
    def call(call_id, name, arguments='{"city":"Paris"}'):
        return {"type": "function_call", "call_id": call_id, "name": name, "arguments": arguments}

    def output(call_id, value):
        return {"type": "function_call_output", "call_id": call_id, "output": value}

    user = {"role": "user", "content": "hi"}
    cases = [
        {},
        {"model": "m"},
        {"input": "hello", "model": "m", "store": False, "include": ["x"], "prompt_cache_key": "k",
         "reasoning": {"effort": "low"}, "instructions": "Be brief."},
        {"input": user},
        {"input": {"role": "user", "content": [{"type": "input_text", "text": "a"},
                                               {"type": "output_text", "text": "b"},
                                               {"type": "input_image", "image_url": "data:image/png;base64,AA", "detail": "low"},
                                               {"type": "input_image", "file_id": "file_1"},
                                               {"type": "input_file", "file_id": "f"}]}},
        {"input": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "x"}]},
                   {"type": "reasoning", "summary": []},
                   {"type": "message", "role": "user", "content": "next"}]},
        {"input": [call("call_1", "get_weather"), output("call_1", "sunny"), user]},
        {"input": [call("call_1", "get_weather"), output("call_1", {"t": 21, "ok": True})]},
        {"input": [call("c1", "get_weather"), call("c2", "noargs", "{}"), output("c1", "a"), output("c2", "b")]},
        {"input": [call("c1", "get_weather")]},
        {"input": [output("c1", "orphan"), user]},
        {"input": [call("c1", ""), call("c2", "   "), call("c3", 5), call("c4", "get_weather")]},
        {"input": [call("c1", "get_weather"), {"type": "message", "role": "user", "content": "mid"}, output("c1", "late")]},
        {"input": [{"role": "user", "content": "droid"}, {"role": "assistant", "content": "cli"}]},
        {"input": [{"type": "shiny_new_item", "x": 1}]},
        {"input": 5},
        {"input": [None, "text item", {"content": "no role"}]},
        {"input": [{"role": "user", "content": []}, {"role": "user", "content": None}]},
        {"instructions": "Only instructions."},
        {"input": [{"type": "function_call", "call_id": "x", "name": "get_weather", "arguments": "{bad"}]},
    ]
    return [{"fn": "convertResponsesApiFormat", "args": [body]} for body in cases]


def binding():
    def parsed(calls, content=""):
        return {"content": content, "toolCalls": calls}

    good = {"id": "call_0", "type": "function",
            "function": {"name": "get_weather", "arguments": '{"city":"Paris"}'}}
    cases = [
        # no tool calls: the parsed value is handed back
        ["text", {"content": "plain", "toolCalls": None}, TOOLS],
        ["text", parsed([], "clean"), TOOLS],
        # calls without a nonce in their arguments
        ["text", parsed([good], "clean"), TOOLS],
        ["text", parsed([good]), None],
        ["text", parsed([good]), []],
        # a nested nonce: it must equal the one drawn for this tools array
        ["text", parsed([dict(good, function={"name": "get_weather",
                                              "arguments": '{"city":"Paris","_nonce":"nope"}'})], "c"), TOOLS],
        # a call whose arguments do not parse
        ["raw", parsed([dict(good, function={"name": "get_weather", "arguments": "{bad"})], "c"), TOOLS],
        # a call that fails its schema, and an unknown tool
        ["raw", parsed([dict(good, function={"name": "get_weather", "arguments": '{"city":5}'})], "c"), TOOLS],
        ["raw", parsed([dict(good, function={"name": "mystery", "arguments": "{}"})], "c"), TOOLS],
        # no schema, an empty schema and a schema that is not an object
        ["raw", parsed([dict(good, function={"name": "noschema", "arguments": "{}"})], "c"), TOOLS],
        ["raw", parsed([dict(good, function={"name": "noargs", "arguments": '{"x":1}'})], "c"), TOOLS],
        ["raw", parsed([dict(good, function={"name": "noschema", "arguments": "{}"})], "c"),
         [{"function": {"name": "noschema", "parameters": "bad"}}]],
        ["raw", parsed([dict(good, function={"name": "noschema", "arguments": "{}"})], "c"),
         [{"function": {"name": "noschema", "parameters": True}}]],
        # several calls in a row, each re-stringified
        ["raw", parsed([good, dict(good, function={"name": "noargs", "arguments": None})], "c"), TOOLS],
        # tool calls that are not objects
        ["raw", parsed(["str", 5]), TOOLS],
    ]
    validate = [
        [[], "get_weather", {"city": "Paris"}],
        [TOOLS, "get_weather", {"city": "Paris"}],
        [TOOLS, "get_weather", {"city": 5}],
        [TOOLS, "get_weather", None],
        [TOOLS, "mystery", {}],
        [TOOLS, "noschema", {"anything": [1, 2]}],
        [TOOLS, "noargs", {"x": 1}],
        [[{"function": {"name": "bad", "parameters": {"type": "nope"}}}], "bad", {}],
        [[{"function": {"name": "ref", "parameters": {"$ref": "https://example.com/s.json"}}}], "ref", {}],
        [[{"function": {"name": "bool", "parameters": False}}], "bool", {}],
        [[{"function": {"name": "fmt", "parameters": {"type": "string", "format": "email"}}}], "fmt", "not-an-email"],
        [[{"function": {"name": "nested", "parameters": {"type": "object", "required": ["a"],
                                                       "properties": {"a": {"type": "array", "items": {"type": "integer"},
                                                                                   "minItems": 2}}}}}], "nested", {"a": [1]}],
        [[{"function": None}], "get_weather", {}],
        ["not a list", "get_weather", {}],
    ]
    return (
        [{"fn": "finalizeBoundCalls", "args": a} for a in cases]
        + [{"fn": "finalizeParsedToolCalls", "args": a} for a in cases]
        + [{"fn": "validateToolArguments", "args": a} for a in validate]
    )


def web_tools():
    tag = '<tool>{"name":"get_weather","arguments":{"city":"Paris"}}</tool>'
    variants = [
        "before " + tag + " after",
        "<tool_call>{\"name\":\"noargs\",\"arguments\":{}}</tool_call>",
        "```json\n" + '{"name":"get_weather","arguments":"not json"}' + "\n```",
        "<tool>{\"name\":\"get_wether\",\"arguments\":{\"city\":\"Paris\"}}</tool>",
        "<tool>{\"command\":\"get_weather\",\"arguments\":{\"city\":\"Paris\"}}</tool>",
        "<tool_call>{\"name\":\"get_weather\",\"arguments\":{\"city\":\"Paris\",\"_nonce\":\"zz\"}}</tool_call>",
        "<tool>{}</tool><tool>{\"name\":\"mystery\",\"arguments\":{}}</tool>",
        "<｜｜DSML｜｜invoke name=\"get_weather\"><｜｜DSML｜｜parameter name=\"city\" string=\"true\">Hanoi</｜｜DSML｜｜parameter></｜｜DSML｜｜invoke>",
        tag + "\n" + tag,
        "<tool>not json</tool>",
    ]
    out = []
    for text in variants:
        out.append({"fn": "parseToolCallsFromText", "args": [text, "call", TOOLS]})
        out.append({"fn": "parseToolCallsFromText", "args": [text]})
    messages = [
        [{"role": "user", "content": "hello"}],
        [{"role": "system", "content": "sys"}, {"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        [{"role": "assistant", "content": "done"}],
        [],
        "not a list",
    ]
    for body, msgs in [({"tools": TOOLS}, messages[0]), ({"tools": TOOLS}, messages[1]),
                       ({"tools": TOOLS}, messages[2]), ({"tools": TOOLS}, messages[3]),
                       ({"tools": TOOLS}, messages[4]), ({"tools": []}, messages[0]),
                       ({"tools": [{"type": "function", "function": {}}]}, messages[0]),
                       ({}, messages[0]), (None, messages[0])]:
        out.append({"fn": "prepareToolMessages", "args": [body, msgs]})
    return out


TABLE = {
    "nr-formats-responses-api": responses_api,
    "nr-translator-deepseek-web-tool-binding": binding,
    "nr-translator-web-tools": web_tools,
}

for case in TABLE[sys.argv[1]]():
    print(json.dumps(case, ensure_ascii=False))
