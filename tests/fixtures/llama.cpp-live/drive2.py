import sys
import threading
import time
import urllib.error

sys.path.insert(0, "/home/rssndr/projects/llmp/tests/fixtures")
import drive

MODEL = "/home/rssndr/models/gemma-4-E2B-it-qat-UD-Q4_K_XL.gguf"
URL = "http://127.0.0.1:18090"
DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]

QUESTIONS = [
    "What files are in this repository? Use the tools to look.",
    "What does src/main.rs do?",
    "Is there anything obviously wrong in it?",
    "Suggest a better name for the main function.",
    "Summarise the repository in one sentence.",
    "What would you test first?",
]


def agent(user_agent, role, tools, turns, change_before, side_call_after, delay=0.0):
    time.sleep(delay)
    client = drive.Client(URL, "openai", MODEL, 128, user_agent, tools.split(","))
    history = [drive.system(DAYS[0], role)]
    for n in range(turns):
        if n in change_before:
            history[0] = drive.system(DAYS[n], role)
        history.append({"role": "user", "content": QUESTIONS[n % len(QUESTIONS)]})
        body = client.body(list(history), stream=(n % 2 == 0))
        reply = client.send(body)
        history.append(reply)
        history.extend(drive.tool_results("openai", reply))
        print(f"{user_agent} turn {n}: {len(history)} messages, "
              f"tool calls: {len(reply.get('tool_calls', []))}", flush=True)
        if side_call_after is not None and n == side_call_after:
            title = client.send(client.body(
                [{"role": "system", "content": "Write a five-word title for this conversation."},
                 {"role": "user", "content": QUESTIONS[0]}], False, tools=False, max_tokens=12))
            print(f"{user_agent} side-call: {title['content'][:40]!r}", flush=True)
    client.get("/v1/models")
    try:
        client.send(client.body([{"role": "user", "content": "hi"}], False) | {"model": "no-such-model"})
    except urllib.error.HTTPError as e:
        print(f"{user_agent} unknown model answered {e.code}", flush=True)


b = threading.Thread(target=agent, args=("real-agent/2", "a reviewer", "read_file,list_dir", 3, set(), None, 2.0))
b.start()
agent("real-agent/1", "a coding agent", "read_file,list_dir,write_file,search_code,run_tests", 6, {2, 3, 4, 5}, 1)
b.join()
print("done", flush=True)
