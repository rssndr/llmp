import argparse
import json
import urllib.error
import urllib.request

SYSTEM = (
    "You are a coding agent working in a small Rust repository. "
    "Read files before changing them, keep changes minimal, and explain what you did in one or two sentences. "
) * 8

TOOLS = [
    {"type": "function", "function": {"name": "read_file", "description": "Read a file from the repository.",
        "parameters": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}}},
    {"type": "function", "function": {"name": "list_dir", "description": "List a directory of the repository.",
        "parameters": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}}},
    {"type": "function", "function": {"name": "write_file", "description": "Write a file in the repository.",
        "parameters": {"type": "object", "properties": {"path": {"type": "string"}, "content": {"type": "string"}},
            "required": ["path", "content"]}}},
    {"type": "function", "function": {"name": "search_code", "description": "Search the repository for a pattern.",
        "parameters": {"type": "object", "properties": {"pattern": {"type": "string"}}, "required": ["pattern"]}}},
    {"type": "function", "function": {"name": "run_tests", "description": "Run the test suite and return the output.",
        "parameters": {"type": "object", "properties": {}}}},
]

DEFAULT_TOOLS = "read_file,list_dir,write_file"

QUESTIONS = [
    "What does src/main.rs do? Use the tools to look.",
    "Is there anything obviously wrong in it?",
    "Suggest a better name for the main function.",
    "Summarise the repository in one sentence.",
    "What would you test first?",
]

FILE = "fn main() {\n    let args: Vec<String> = std::env::args().collect();\n    println!(\"{}\", args.len());\n}\n"


def system(day, role):
    return {"role": "system", "content": f"You are {role}. {SYSTEM}Today is {day}."}


class Client:
    def __init__(self, base, api, model, max_tokens, user_agent, tools):
        self.base = base.rstrip("/")
        self.api = api
        self.model = model
        self.max_tokens = max_tokens
        self.user_agent = user_agent
        self.tools = [t for t in TOOLS if t["function"]["name"] in tools]

    def body(self, messages, stream, tools=True, max_tokens=None):
        limit = max_tokens or self.max_tokens
        body = {"model": self.model, "messages": messages, "stream": stream}
        if tools:
            body["tools"] = self.tools
        if self.api == "ollama":
            body["think"] = False
            body["options"] = {"num_predict": limit, "temperature": 0, "seed": 1}
        else:
            body["max_tokens"] = limit
            body["temperature"] = 0
            body["seed"] = 1
        return body

    def path(self):
        return "/api/chat" if self.api == "ollama" else "/v1/chat/completions"

    def send(self, body):
        request = urllib.request.Request(self.base + self.path(), data=json.dumps(body).encode(),
                                         headers={"content-type": "application/json", "user-agent": self.user_agent})
        with urllib.request.urlopen(request) as response:
            raw = response.read().decode()
        if not body["stream"]:
            reply = json.loads(raw)
            message = reply["message"] if self.api == "ollama" else reply["choices"][0]["message"]
            return {"role": "assistant", "content": message.get("content") or "",
                    **({"tool_calls": message["tool_calls"]} if message.get("tool_calls") else {})}
        return merge_ndjson(raw) if self.api == "ollama" else merge_sse(raw)

    def get(self, path):
        request = urllib.request.Request(self.base + path, headers={"user-agent": self.user_agent})
        with urllib.request.urlopen(request) as response:
            response.read()


def merge_sse(raw):
    content, calls = "", {}
    for line in raw.splitlines():
        if not line.startswith("data:") or line[5:].strip() == "[DONE]":
            continue
        event = json.loads(line[5:])
        for choice in event.get("choices", []):
            delta = choice.get("delta", {})
            content += delta.get("content") or ""
            for call in delta.get("tool_calls") or []:
                slot = calls.setdefault(call.get("index", 0), {"id": None, "type": "function",
                                                               "function": {"name": "", "arguments": ""}})
                slot["id"] = call.get("id") or slot["id"]
                function = call.get("function", {})
                slot["function"]["name"] = slot["function"]["name"] or function.get("name", "")
                slot["function"]["arguments"] += function.get("arguments") or ""
    message = {"role": "assistant", "content": content}
    if calls:
        message["tool_calls"] = [calls[i] for i in sorted(calls)]
    return message


def merge_ndjson(raw):
    content, calls = "", []
    for line in raw.splitlines():
        if line.strip():
            message = json.loads(line).get("message", {})
            content += message.get("content") or ""
            calls += message.get("tool_calls") or []
    message = {"role": "assistant", "content": content}
    if calls:
        message["tool_calls"] = calls
    return message


def tool_results(api, message):
    results = []
    for call in message.get("tool_calls", []):
        name = call["function"]["name"]
        content = {"read_file": FILE, "list_dir": "src/\nCargo.toml\n", "search_code": "src/main.rs:2: args",
                   "run_tests": "test result: ok. 3 passed"}.get(name, "ok")
        if api == "ollama":
            results.append({"role": "tool", "tool_name": name, "content": content})
        else:
            results.append({"role": "tool", "tool_call_id": call.get("id"), "content": content})
    return results


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", required=True)
    parser.add_argument("--api", choices=["openai", "ollama"], required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--max-tokens", type=int, default=160)
    parser.add_argument("--user-agent", default="llmp-drive/1")
    parser.add_argument("--tools", default=DEFAULT_TOOLS)
    parser.add_argument("--role", default="a coding agent")
    parser.add_argument("--script", choices=["session", "turns"], default="session")
    args = parser.parse_args()
    client = Client(args.url, args.api, args.model, args.max_tokens, args.user_agent, args.tools.split(","))
    questions = QUESTIONS if args.script == "session" else [f"As {args.role}: {q}" for q in QUESTIONS]

    history = [system("Monday", args.role)]
    last_body = None

    def turn(question, stream):
        nonlocal last_body
        history.append({"role": "user", "content": question})
        last_body = client.body(list(history), stream)
        reply = client.send(last_body)
        history.append(reply)
        history.extend(tool_results(args.api, reply))
        print(f"{args.user_agent} ({args.role}) stream={stream}: {len(history)} messages, "
              f"tool calls: {len(reply.get('tool_calls', []))}")

    if args.script == "turns":
        for n, question in enumerate(questions):
            turn(question, n % 2 == 0)
        return

    turn(QUESTIONS[0], True)
    turn(QUESTIONS[1], False)
    title = client.send(client.body([{"role": "system", "content": "Write a five-word title for this conversation."},
                                     {"role": "user", "content": QUESTIONS[0]}], False, tools=False, max_tokens=12))
    print("side-call:", repr(title["content"][:40]))
    turn(QUESTIONS[2], True)
    history[0] = system("Tuesday", args.role)
    turn(QUESTIONS[3], True)
    turn(QUESTIONS[4], False)
    client.send(dict(last_body, stream=True))
    print("repeated the last turn streamed")
    client.get("/api/tags" if args.api == "ollama" else "/v1/models")
    try:
        client.send(client.body([{"role": "user", "content": "hi"}], False) | {"model": "no-such-model"})
    except urllib.error.HTTPError as e:
        print("unknown model answered", e.code)


if __name__ == "__main__":
    main()
