import json
import random
import sys
import threading
import time
import urllib.request

sys.path.insert(0, "/home/rssndr/projects/llmp/tests/fixtures")
import drive

URL = "http://127.0.0.1:18090"
MODEL = "/home/rssndr/models/Sage-A1.5-Q4_K_M.gguf"
AGENTS = ["soak-agent-alpha/1", "soak-agent-beta/1", "soak-agent-gamma/1"]

FILLER = (
    "The workspace is a Rust project with several crates. "
    "Read the relevant files before proposing changes. "
    "Keep edits minimal and explain your reasoning briefly. "
)

QUESTIONS = drive.QUESTIONS + [
    "Which crate would you refactor first, and why?",
    "Find the function that parses arguments and summarise it.",
    "Are there any unused dependencies? Check with the tools.",
    "Write a short test plan for the main module.",
]

WEEKDAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]


def log(msg):
    print(f"[{time.strftime('%H:%M:%S')}] {msg}", flush=True)


def make_system(rng, length, date_variant, day_idx):
    role = rng.choice(["a careful coding agent", "a senior Rust engineer", "a pragmatic reviewer"])
    target = {"short": 250, "medium": 1500, "long": 5000}[length]
    content = f"You are {role}. "
    while len(content) < target:
        content += FILLER
    if date_variant == "iso":
        content += f"Current date: 2026-12-{day_idx:02d}."
    elif date_variant == "weekday":
        content += f"Today is {WEEKDAYS[day_idx % 7]}."
    return {"role": "system", "content": content}


def bump_date(msg, date_variant, day_idx):
    if date_variant == "iso":
        old, new = f"2026-12-{day_idx:02d}", f"2026-12-{day_idx + 1:02d}"
    elif date_variant == "weekday":
        old, new = WEEKDAYS[day_idx % 7], WEEKDAYS[(day_idx + 1) % 7]
    else:
        return day_idx
    if old in msg["content"]:
        msg["content"] = msg["content"].replace(old, new)
        return day_idx + 1
    return day_idx


def new_client(agent, tools, max_tokens):
    client = drive.Client(URL, "openai", MODEL, max_tokens, agent, tools)
    original_body = client.body

    def body(messages, stream, tools=True, max_tokens=None):
        b = original_body(messages, stream, tools, max_tokens)
        b["chat_template_kwargs"] = {"enable_thinking": False}
        return b

    client.body = body
    return client


def send_with_retry(client, body, failures):
    for attempt in range(3):
        try:
            return client.send(body)
        except Exception as e:
            failures[0] += 1
            log(f"  request failed ({e}); attempt {attempt + 1}/3")
            time.sleep(5 * (attempt + 1))
    return None


def run_turns(client, agent, rng, turns, system_msg, date_variant, day_idx,
              change_at, side_call_at, stream, max_tokens, failures, tag, break_every=False):
    messages = [system_msg]
    for turn in range(1, turns + 1):
        if date_variant != "none" and ((break_every and turn >= 2) or change_at == turn):
            day_idx = bump_date(system_msg, date_variant, day_idx)
            log(f"  {tag} turn {turn}: date changed (system prompt break)")
        if side_call_at == turn:
            side = new_client(agent, "", 12)
            title_body = side.body([{"role": "user", "content": "Give this conversation a title in three words."}],
                                   False, tools=False, max_tokens=12)
            send_with_retry(side, title_body, failures)
            log(f"  {tag} turn {turn}: title side-call sent")
        question = rng.choice(QUESTIONS)
        messages.append({"role": "user", "content": question})
        body = client.body(messages, stream, tools=True, max_tokens=max_tokens)
        reply = send_with_retry(client, body, failures)
        if reply is None:
            log(f"  {tag} turn {turn}: giving up on this session")
            return
        messages.append(reply)
        calls = reply.get("tool_calls") or []
        log(f"  {tag} turn {turn}: ok, tool_calls={len(calls)}")
        if calls:
            messages.extend(drive.tool_results("openai", reply))
            follow = client.body(messages, stream, tools=True, max_tokens=max_tokens)
            reply2 = send_with_retry(client, follow, failures)
            if reply2 is not None:
                messages.append(reply2)


def concurrent_session(agent, rng, failures):
    time.sleep(rng.uniform(2, 10))
    client = new_client(agent, "read_file,list_dir", 64)
    system_msg = make_system(rng, "short", "none", 0)
    log(f"  [concurrent] {agent} starting 2-turn session")
    run_turns(client, agent, rng, 2, system_msg, "none", 0, None, None,
              False, 64, failures, f"concurrent:{agent}")


def main():
    rng = random.Random(20261227)
    failures = [0]
    session = 0
    log("soak driver starting")
    while True:
        session += 1
        agent = AGENTS[session % len(AGENTS)]
        length = rng.choice(["short", "medium", "medium", "long"])
        date_variant = rng.choice(["iso", "iso", "weekday", "none"])
        day_idx = rng.randint(1, 20)
        tools = rng.choice(["read_file,list_dir,write_file,search_code,run_tests",
                            "read_file,list_dir,write_file", "read_file,list_dir"])
        turns = rng.randint(4, 8)
        max_tokens = rng.choice([64, 96, 128, 192])
        stream = rng.random() < 0.5
        forced_break = session % 3 == 0
        if forced_break and date_variant == "none":
            date_variant = "iso"
        break_every = forced_break
        change_at = None if break_every else (rng.randint(2, turns - 1) if rng.random() < 0.3 else None)
        side_call_at = 3 if rng.random() < 0.5 else None

        log(f"session {session}: agent={agent} len={length} date={date_variant} "
            f"tools={tools.count(',') + 1} turns={turns} max_tok={max_tokens} "
            f"stream={stream} change_at={change_at} break_every={break_every} side_call_at={side_call_at}")

        client = new_client(agent, tools, max_tokens)
        system_msg = make_system(rng, length, date_variant, day_idx)

        threads = []
        if session % 8 == 0:
            other = AGENTS[(session + 1) % len(AGENTS)]
            t = threading.Thread(target=concurrent_session, args=(other, rng, failures), daemon=True)
            t.start()
            threads.append(t)

        run_turns(client, agent, rng, turns, system_msg, date_variant, day_idx,
                  change_at, side_call_at, stream, max_tokens, failures, f"s{session}",
                  break_every=break_every)

        for t in threads:
            t.join(timeout=120)

        if failures[0] >= 5:
            log(f"too many failures ({failures[0]}); backing off 60s")
            time.sleep(60)
            failures[0] = 0

        gap = rng.uniform(5, 90)
        log(f"session {session} done; sleeping {gap:.0f}s")
        time.sleep(gap)


if __name__ == "__main__":
    main()
