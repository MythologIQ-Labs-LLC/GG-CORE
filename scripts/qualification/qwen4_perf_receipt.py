"""Read only the timed CLI request's tagged terminal record (#289)."""
import json

from journey_cli import JourneyError


def counts(stream, tag, limit):
    prefix = b"gg-core-stream:" + tag.encode("ascii") + b":"
    stream.seek(0)
    record = None
    for line in stream:
        if line.startswith(prefix):
            if record is not None:
                raise JourneyError("perf-stream-receipt")
            record = line[len(prefix):]
    try:
        data = json.loads(record or b"")
        prompt, generated = data["prompt_tokens"], data["completion_tokens"]
        if (data["finish_reason"] in ("stop", "length")
                and type(prompt) is int and prompt > 0
                and type(generated) is int and 0 < generated <= limit):
            return prompt, generated
    except (ValueError, TypeError, KeyError):
        pass
    raise JourneyError("perf-stream-receipt")
