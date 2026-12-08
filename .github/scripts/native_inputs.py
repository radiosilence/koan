"""Whether a change to the shared build inputs reaches the apps.

`Cargo.lock`, the tasks in `mise-tasks/` and `mise.toml` are edited for every
part of the workspace, so a change to one says nothing on its own about the
Apple or Android builds. This prints `apple=true|false` and
`android=true|false` for the change between two commits:

- Cargo.lock: a package koan-ffi depends on, directly or not, was added,
  removed or changed. The lock lists every target's dependencies, so the
  Apple-only crates are in that closure too.
- mise-tasks/: a task the Apple jobs run, or one those tasks run (`depends`
  or `mise run`), changed. The Android job runs Gradle, not a task.
- mise.toml: a tool the Android job installs, or anything outside [tools],
  such as the task templates, which any task may extend.

    python3 native_inputs.py BASE HEAD
"""

import re
import subprocess
import sys
import tomllib

APPLE_ROOTS = {
    "bindings:swift",
    "ios:typecheck",
    "tv:typecheck",
    "tv:build",
    "ios:testflight",
    "tv:testflight",
}
ANDROID_TOOLS = {"rust", "java", "cargo:cargo-ndk"}
TASKS = "mise-tasks/"


def git(*args):
    out = subprocess.run(["git", *args], capture_output=True, text=True)
    return out.stdout if out.returncode == 0 else ""


def show(rev, path):
    return git("show", f"{rev}:{path}")


def lock_reaches_ffi(old, new):
    def packages(text):
        return tomllib.loads(text).get("package", []) if text else []

    def key(p):
        return (p["name"], p["version"])

    before = {key(p): p for p in packages(old)}
    after = {key(p): p for p in packages(new)}
    changed = {k[0] for k in before.keys() ^ after.keys()}
    changed |= {k[0] for k in before.keys() & after.keys() if before[k] != after[k]}
    if not changed:
        return False
    graph = {}
    for p in [*before.values(), *after.values()]:
        graph.setdefault(p["name"], set()).update(d.split()[0] for d in p.get("dependencies", []))
    seen, stack = set(), ["koan-ffi"]
    while stack:
        name = stack.pop()
        if name not in seen:
            seen.add(name)
            stack.extend(graph.get(name, ()))
    return bool(changed & seen)


def task_name(path):
    """mise-tasks/tv/test/pair is `tv:test:pair`; a group's _default is the group."""
    parts = path.removeprefix(TASKS).split("/")
    if parts[-1] == "_default":
        parts.pop()
    return ":".join(parts)


DEPENDS = re.compile(r"^#MISE depends=(\[.*\])", re.M)
RUNS = re.compile(r"\bmise\s+run\s+(?:-\S+\s+)*([a-z][\w:-]*)")


def calls(text):
    """The tasks a task file runs: its `depends`, and `mise run` in its body."""
    names = set()
    for listed in DEPENDS.findall(text):
        names |= {entry.split()[0] for entry in re.findall(r'"([^"]+)"', listed)}
    return names | set(RUNS.findall(text))


def tasks_reach_apple(base, head):
    changed = {task_name(p) for p in git("diff", "--name-only", base, head, "--", TASKS).split()}
    if not changed:
        return False
    graph = {}
    for rev in (base, head):
        for path in git("ls-tree", "-r", "--name-only", rev, "--", TASKS).split():
            graph.setdefault(task_name(path), set()).update(calls(show(rev, path)))
    seen, stack = set(), list(APPLE_ROOTS)
    while stack:
        name = stack.pop()
        if name not in seen:
            seen.add(name)
            stack.extend(graph.get(name, ()))
    return bool(changed & seen)


def outside_tools(old, new):
    before = tomllib.loads(old) if old else {}
    after = tomllib.loads(new) if new else {}
    tools_before, tools_after = before.pop("tools", {}), after.pop("tools", {})
    return before != after, tools_before, tools_after


def main():
    base, head = sys.argv[1:3]
    lock = lock_reaches_ffi(show(base, "Cargo.lock"), show(head, "Cargo.lock"))
    tasks = tasks_reach_apple(base, head)
    config, tools_before, tools_after = outside_tools(show(base, "mise.toml"), show(head, "mise.toml"))
    android_tools = any(tools_before.get(t) != tools_after.get(t) for t in ANDROID_TOOLS)
    print(f"apple={str(lock or tasks or config).lower()}")
    print(f"android={str(lock or config or android_tools).lower()}")


main()
