import json
import re
import sys

HOME = re.compile(r"(/home|/Users)/[^/\"\s]+/")


def redact(value):
    if isinstance(value, str):
        return HOME.sub(r"\1/user/", value)
    if isinstance(value, list):
        return [redact(v) for v in value]
    if isinstance(value, dict):
        return {k: redact(v) for k, v in value.items() if k.lower() not in ("authorization", "cookie")}
    return value


def main():
    for path in sys.argv[1:]:
        with open(path) as f:
            lines = [json.loads(line) for line in f if line.strip()]
        with open(path, "w") as f:
            for record in lines:
                f.write(json.dumps(redact(record), separators=(",", ":"), ensure_ascii=False) + "\n")
        print(f"{path}: {len(lines)} records")


if __name__ == "__main__":
    main()
