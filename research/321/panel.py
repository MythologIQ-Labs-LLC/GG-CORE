"""#321 research only: deterministic synthetic full/selected context panel.

Not a consumer fixture and not the external comparator the issue requires. It
gives a fixed, offline, self-scoring recall task so the local cost cells (tokens,
prefill, latency, memory) can be measured on matched inputs. The selected arm is
an oracle selection (the target record plus its two nearest distractors), so it
bounds the benefit from above and says nothing about selection misses.

Every value derives from SHA-256 of a fixed seed; no random module, no I/O
other than writing the panel JSON to stdout.
"""
import argparse
import hashlib
import json
import sys

SEED = "gg-core-321-panel-v1"
NAMES = ("Avery", "Blake", "Casey", "Devon", "Ellis", "Finley", "Gray", "Harper",
         "Indra", "Jules", "Kiran", "Lane", "Morgan", "Noor", "Oakley", "Perry")
ITEMS = ("copper wire", "glass jars", "oak planks", "wool yarn", "steel bolts", "clay tiles",
         "linen cloth", "brass hinges", "cedar posts", "tin sheets", "rope coils", "wax blocks",
         "iron nails", "salt bags", "ink bottles", "lamp oil")
CITIES = ("Harlow", "Quenby", "Tarrin", "Ostley", "Brindle", "Marlow", "Sefton", "Wexcombe",
          "Dunmere", "Calder", "Fenwick", "Yarrow", "Pellham", "Rusholt", "Almsby", "Kettering")
QUESTION = "How many crates of {item} did {name} ship to {city}? Reply with the number only."
RECORD = "Record {n}: on day {day}, {name} shipped {qty} crates of {item} to {city}."


def draw(case, field, modulus):
    """Integer in [0, modulus) fixed by seed, case index and field label."""
    digest = hashlib.sha256(f"{SEED}:{case}:{field}".encode("utf-8")).digest()
    return int.from_bytes(digest[:8], "big") % modulus


def triple(case, label):
    return (draw(case, label + "name", 16), draw(case, label + "item", 16),
            draw(case, label + "city", 16))


def filler(case, slot, target):
    """A distractor row that never repeats the target (name, item, city)."""
    name, item, city = triple(case, f"r{slot}")
    if (name, item, city) == target:
        city = (city + 1) % 16
    return name, item, city, 11 + draw(case, f"r{slot}qty", 988)


def rows(case, records):
    """Ordered ledger rows and the indexes of the three selected rows."""
    name, item, city = target = triple(case, "t")
    qty = 11 + draw(case, "tqty", 988)
    near = [(name, item, (city + 1 + draw(case, "n0", 15)) % 16, (qty - 11 + 1) % 988 + 11),
            (name, (item + 1 + draw(case, "n1", 15)) % 16, city, (qty - 11 + 2) % 988 + 11)]
    out = [filler(case, slot, target) for slot in range(records - 3)]
    seen = dict.fromkeys(draw(case, f"pos{k}", records) for k in range(64))
    picks = sorted(list(seen)[:3])
    if len(picks) < 3:
        raise ValueError("too few records")
    order = draw(case, "order", 3)
    special = [near[0], near[1]]
    special.insert(order, (name, item, city, qty))
    for index, row in zip(picks, special):
        out.insert(index, row)
    return out, picks, picks[order], qty


def render(indexed_rows, question):
    lines = [RECORD.format(n=n + 1, day=1 + (n * 7) % 360, name=NAMES[a], qty=q,
                           item=ITEMS[b], city=CITIES[c]) for n, (a, b, c, q) in indexed_rows]
    text = "Shipping ledger:\n" + "\n".join(lines) + "\n\nQuestion: " + question
    return [{"role": "user", "content": text}]


def build_case(case, records):
    ledger, picks, target_index, qty = rows(case, records)
    name, item, city, _ = ledger[target_index]
    question = QUESTION.format(item=ITEMS[item], name=NAMES[name], city=CITIES[city])
    indexed = list(enumerate(ledger))
    return {"case_sha256": hashlib.sha256(f"{SEED}:{case}:{question}".encode("utf-8")).hexdigest(),
            "expected": qty, "target_record": target_index + 1, "records": records,
            "arms": {"full": render(indexed, question),
                     "selected": render([indexed[i] for i in picks], question)}}


def build(cases, records):
    if type(cases) is not int or type(records) is not int or cases < 1 or records < 4:
        raise ValueError("cases must be >= 1 and records >= 4")
    panel = [build_case(case, records) for case in range(cases)]
    if len({c["case_sha256"] for c in panel}) != cases:
        raise ValueError("case identity collision")
    return {"schema": "gg-core-321-synthetic-panel-v1", "seed": SEED, "records": records,
            "cases": panel}


def digest(panel):
    """Identity of a panel: SHA-256 of its canonical JSON."""
    canonical = json.dumps(panel, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(canonical).hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--cases", type=int, default=40)
    parser.add_argument("--records", type=int, default=200)
    args = parser.parse_args()
    try:
        result = build(args.cases, args.records)
    except ValueError as exc:
        sys.exit(f"Invalid panel request: {exc}")
    json.dump(result, sys.stdout, sort_keys=True, separators=(",", ":"))
    print(file=sys.stderr)
    print(f"panel_sha256={digest(result)}", file=sys.stderr)
