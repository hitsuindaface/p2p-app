#!/usr/bin/env python3
"""Scores the user test (docs/user-test.md): each person's System Usability
Scale (SUS) score, the mean, and how many finished the tasks in time.

Input: a CSV file with one row per person and these columns:

    person      an ID such as P1 (no names)
    seconds     time for all three tasks, from the stopwatch
    finished    yes if the person finished all three tasks, otherwise no
    q1 ... q10  the ten SUS answers, 1 (strongly disagree) to 5 (strongly agree)

Scoring (standard SUS): odd questions give answer - 1, even questions give
5 - answer; the sum times 2.5 is the score, 0 to 100.

Pass (criterion C4, user part): mean SUS >= 68, and every person finished the
three tasks in under 180 seconds.

Usage:  python3 testlab/sus.py docs/results/user-test.csv
Uses only the Python standard library.
"""

import argparse
import csv
import statistics
import sys

SUS_PASS = 68.0
TIME_LIMIT = 180  # seconds
QUESTIONS = [f"q{i}" for i in range(1, 11)]


def sus_score(answers: list[int]) -> float:
    total = 0
    for i, a in enumerate(answers, start=1):
        total += (a - 1) if i % 2 == 1 else (5 - a)
    return total * 2.5


def read_rows(path: str):
    with open(path, newline="", encoding="utf-8") as f:
        reader = csv.DictReader(f)
        missing = {"person", "seconds", "finished", *QUESTIONS} - set(reader.fieldnames or [])
        if missing:
            raise ValueError(f"missing columns: {', '.join(sorted(missing))}")
        for line, row in enumerate(reader, start=2):
            try:
                answers = [int(row[q]) for q in QUESTIONS]
                seconds = float(row["seconds"])
            except ValueError as e:
                raise ValueError(f"line {line}: {e}") from e
            if any(not 1 <= a <= 5 for a in answers):
                raise ValueError(f"line {line}: answers must be 1 to 5")
            finished = row["finished"].strip().lower() in ("yes", "y", "true", "1")
            yield row["person"].strip(), seconds, finished, answers


def main() -> int:
    parser = argparse.ArgumentParser(description="Score the SUS answers of the user test.")
    parser.add_argument("csv", help="the answers, one row per person")
    args = parser.parse_args()
    try:
        rows = list(read_rows(args.csv))
    except (OSError, ValueError) as e:
        print(f"sus.py: {e}", file=sys.stderr)
        return 2
    if not rows:
        print("sus.py: no rows", file=sys.stderr)
        return 2

    print(f"{'Person':<10} {'SUS':>6} {'Seconds':>8}  In time")
    scores, in_time = [], 0
    for person, seconds, finished, answers in rows:
        score = sus_score(answers)
        scores.append(score)
        ok = finished and seconds < TIME_LIMIT
        in_time += ok
        print(f"{person:<10} {score:6.1f} {seconds:8.0f}  {'yes' if ok else 'no'}")
    mean = statistics.mean(scores)
    print()
    print(f"Mean SUS: {mean:.1f} (pass: {SUS_PASS:g} or higher)")
    print(f"Finished all three tasks in under {TIME_LIMIT} s: {in_time} of {len(rows)}")
    ok = mean >= SUS_PASS and in_time == len(rows)
    print(f"User test: {'PASS' if ok else 'FAIL'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
