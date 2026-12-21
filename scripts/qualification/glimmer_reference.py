"""#335 development reference checks for Muse Glimmer 1.5 (no model execution).

Compares GG-CORE behaviour with Meta's official serving template and tokenizer
(meta-models/muse-inference 2324b706, tokenizers/glimmer_1_5). Prints only
equality, counts and digests; never reasoning text. Run with -I from a
separate virtual environment holding gguf, jinja2 and transformers.

  template  GGUF -> exact embedded chat template bytes and SHA-256
  render    template -> turn-1 prompt (reasoning_effort=low, fixed date)
  history   compare GG-CORE turn-2 history with the official rendering
  parse     Meta parse_response on GG-CORE visible output, before/after fix
  tokens    GG-CORE prompt IDs vs the HF tokenizer and apply_chat_template
"""
import argparse
import hashlib
import re
import sys

META_TEMPLATE_SHA256 = "ea996e9c9830d740c1527fbd51a3dd88ef2633bbfce9a6e969b2d617af5f5be3"
DATE = "2026-12-20"
TURN1 = "My name is Orla and my favourite number is 17. Please greet me in one short sentence."
TURN2 = "What is my name and my favourite number?"
FIXTURES = {
    "meta_reference": " to=self<|message|>plan<|eom|><|start|>assistant to=user<|message|>answer<|eot|>",
    "ggcore_before_fix": " to=self<|message|>plan<|start|>assistant to=user<|message|>answer",
    "ggcore_after_fix": " to=self<|message|>plan<|eom|><|start|>assistant to=user<|message|>answer",
    "commentary_before_fix": " to=commentary<|message|>update<|start|>assistant to=user<|message|>answer",
    "commentary_after_fix": " to=commentary<|message|>update<|eom|><|start|>assistant to=user<|message|>answer",
}


def template(args):
    from gguf import GGUFReader
    field = GGUFReader(args.gguf).fields["tokenizer.chat_template"]
    data = bytes(field.parts[field.data[0]])
    with open(args.out, "wb") as out:
        out.write(data)
    digest = hashlib.sha256(data).hexdigest()
    print(f"TEMPLATE sha256={digest} matches_meta_pin={digest == META_TEMPLATE_SHA256}")


def compiled(path):
    import jinja2
    src = open(path, encoding="utf-8").read()
    # The HF-only {% generation %} tag marks training spans; output is unchanged.
    src = re.sub(r"\{%-?\s*(end)?generation\s*-?%\}", "", src)
    env = jinja2.Environment(extensions=["jinja2.ext.loopcontrols"])

    def raise_exception(message):
        raise ValueError(message)
    env.globals["raise_exception"] = raise_exception
    return env.from_string(src)


def rendered(path, messages):
    return compiled(path).render(messages=messages, add_generation_prompt=True,
                                 bos_token="<|begin_of_text|>", reasoning_effort="low",
                                 current_date=DATE)


def render(args):
    sys.stdout.write(rendered(args.template, [{"role": "user", "content": TURN1}]))


def history(args):
    special = open(args.turn1, encoding="utf-8").read()
    pattern = r" to=self<\|message\|>(.*?)<\|eom\|><\|start\|>assistant to=user<\|message\|>(.*)"
    match = re.fullmatch(pattern, special, re.S)
    if not match:
        sys.exit("HISTORY turn 1 is not in self -> user form")
    messages = [{"role": "user", "content": TURN1},
                {"role": "assistant", "reasoning_content": match[1], "content": match[2]},
                {"role": "user", "content": TURN2}]
    official = rendered(args.template, messages)
    ours = open(args.history, encoding="utf-8").read()
    diff = next((i for i, (a, b) in enumerate(zip(official, ours)) if a != b), None)
    print(f"HISTORY equal={official == ours} official_chars={len(official)} "
          f"ggcore_chars={len(ours)} first_diff={diff}")


def parse(args):
    from transformers import AutoTokenizer
    tok = AutoTokenizer.from_pretrained(args.tokenizer, local_files_only=True)
    prefix = tok.apply_chat_template([{"role": "user", "content": "Hello"}], tokenize=False,
                                     current_date="2026-09-02", add_generation_prompt=True)
    for name, text in FIXTURES.items():
        print(f"PARSE case={name} result={tok.parse_response(text, prefix=prefix)!r}")


def tokens(args):
    from transformers import AutoTokenizer
    tok = AutoTokenizer.from_pretrained(args.tokenizer, local_files_only=True)
    prompt = open(args.prompt, encoding="utf-8").read()
    ref = tok(prompt, add_special_tokens=False)["input_ids"]
    ours = [int(x) for x in open(args.ids).read().split(",")]
    via = tok.apply_chat_template([{"role": "user", "content": TURN1}], tokenize=True,
                                  add_generation_prompt=True, reasoning_effort="low",
                                  current_date=DATE)
    via = list(via["input_ids"] if hasattr(via, "keys") else via)
    print(f"TOK hf_n={len(ref)} ggcore_n={len(ours)} equal={ref == ours} "
          f"hf_bos={ref.count(200000)} ggcore_bos={ours.count(200000)} "
          f"apply_chat_template_equal={via == ours}")


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)
    for name, func, params in [
        ("template", template, ["gguf", "out"]),
        ("render", render, ["template"]),
        ("history", history, ["template", "turn1", "history"]),
        ("parse", parse, ["tokenizer"]),
        ("tokens", tokens, ["tokenizer", "prompt", "ids"]),
    ]:
        command = sub.add_parser(name)
        for param in params:
            command.add_argument(param)
        command.set_defaults(func=func)
    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
