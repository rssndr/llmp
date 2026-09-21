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
]

QUESTIONS = [
    "What does src/main.rs do? Use the tools to look.",
    "Is there anything obviously wrong in it?",
    "Suggest a better name for the main function.",
    "Summarise the repository in one sentence.",
    "What would you test first?",
]

FILE = "fn main() {\n    let args: Vec<String> = std::env::args().collect();\n    println!(\"{}\", args.len());\n}\n"


def system(day):
    return {"role": "system", "content": f"{SYSTEM}Today is {day}."}


class Client:
    def __init__(self, base, api, model, max_tokens):
        self.base = base.rstrip("/")
        self.api = api
        self.model = model
        self.max_tokens = max_tokens

    def body(self, messages, stream, tools=True, max_tokens=None):
        limit = max_tokens or self.max_tokens
        body = {"model": self.model, "messages": messages, "stream": stream}
        if tools:
            body["tools"] = TOOLS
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
                                         headers={"content-type": "application/json", "user-agent": "llmp-drive/1"})
        with urllib.request.urlopen(request) as response:
            raw = response.read().decode()
        if not body["stream"]:
            reply = json.loads(raw)
            message = reply["message"] if self.api == "ollama" else reply["choices"][0]["message"]
            return {"role": "assistant", "content": message.get("content") or "",
                    **({"tool_calls": message["tool_calls"]} if message.get("tool_calls") else {})}
        return merge_ndjson(raw) if self.api == "ollama" else merge_sse(raw)

    def get(self, path):
        request = urllib.request.Request(self.base + path, headers={"user-agent": "llmp-drive/1"})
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
        content = FILE if name == "read_file" else "src/\nCargo.toml\n" if name == "list_dir" else "ok"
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
    args = parser.parse_args()
    client = Client(args.url, args.api, args.model, args.max_tokens)

    history = [system("Monday")]
    last_body = None

    def turn(question, stream):
        nonlocal last_body
        history.append({"role": "user", "content": question})
        last_body = client.body(list(history), stream)
        reply = client.send(last_body)
        history.append(reply)
        history.extend(tool_results(args.api, reply))
        print(f"turn stream={stream}: {len(history)} messages, tool calls: {len(reply.get('tool_calls', []))}")

    turn(QUESTIONS[0], True)
    turn(QUESTIONS[1], False)
    title = client.send(client.body([{"role": "system", "content": "Write a five-word title for this conversation."},
                                     {"role": "user", "content": QUESTIONS[0]}], False, tools=False, max_tokens=12))
    print("side-call:", repr(title["content"][:40]))
    turn(QUESTIONS[2], True)
    history[0] = system("Tuesday")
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
