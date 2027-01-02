#!/usr/bin/env python3
"""Slotsync generator app: regenerate the .claude/skills slot from the
canonical .agents/skills tree.

Semantics mirror the fleet's slotsync discipline: the .agents
tree is the single hand-edited home; the
.claude tree is a generated copy. Each slot's own top-level
README.md is slot-local and is never copied or deleted. Prints a
sha256 manifest of the generated tree.
"""
import hashlib
import os
import shutil
import sys


def tree(base):
    out = {}
    if not os.path.isdir(base):
        return out
    for dirpath, _dirs, files in os.walk(base):
        for name in files:
            full = os.path.join(dirpath, name)
            rel = os.path.relpath(full, base)
            if rel == "README.md":
                continue
            out[rel] = full
    return out


def main():
    root = sys.argv[1] if len(sys.argv) > 1 else "."
    src = os.path.join(root, ".agents", "skills")
    dst = os.path.join(root, ".claude", "skills")
    src_files = tree(src)
    dst_files = tree(dst)
    for rel in sorted(set(dst_files) - set(src_files)):
        os.remove(dst_files[rel])
        print(f"removed {rel}")
    for rel, full in sorted(src_files.items()):
        target = os.path.join(dst, rel)
        with open(full, "rb") as f:
            data = f.read()
        if os.path.exists(target):
            with open(target, "rb") as f:
                if f.read() == data:
                    continue
        os.makedirs(os.path.dirname(target), exist_ok=True)
        shutil.copyfile(full, target)
        print(f"updated {rel}")
    print("manifest (sha256 of generated slot):")
    for rel, full in sorted(tree(dst).items()):
        with open(full, "rb") as f:
            print(f"  {hashlib.sha256(f.read()).hexdigest()}  .claude/skills/{rel}")


if __name__ == "__main__":
    main()
