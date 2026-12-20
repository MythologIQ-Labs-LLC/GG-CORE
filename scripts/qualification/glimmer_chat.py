"""#335 offline reference for Glimmer 1.5 text-only assistant turns.

Feed raw generated token pieces BEFORE control stripping. Map actual special
token IDs to the enum, never infer control events from text. The prompt has
already supplied <|start|>assistant. Only commit finish() to history.
Reference: meta-models/muse-inference@2324b706, tokenizers/glimmer_1_5.
This probe neither logs nor returns intermediate message content.
"""
from enum import Enum


class Control(Enum):
    START = "<|start|>"
    MESSAGE = "<|message|>"
    EOM = 200007
    EOT = 200008


class InvalidTurn(ValueError):
    def __init__(self):
        super().__init__("incomplete or unsupported Glimmer turn")


class Turn:
    def __init__(self):
        self.state = "header"
        self.header = b"assistant"
        self.answer = bytearray()

    def reject(self):
        self.state = "failed"
        self.answer.clear()
        self.header = b""
        raise InvalidTurn()

    def feed(self, piece):
        """Return only user-directed bytes. Discard provisional output on error."""
        if self.state == "header":
            if isinstance(piece, bytes) and len(self.header) + len(piece) <= 32:
                self.header += piece
            elif piece is Control.MESSAGE:
                self._route()
            else:
                self.reject()
        elif self.state == "intermediate":
            if piece is Control.EOM:
                self.state = "start"
            elif not isinstance(piece, bytes):
                self.reject()
        elif self.state == "start" and piece is Control.START:
            self.state = "header"
            self.header = b""
        elif self.state == "user":
            return self._visible(piece)
        else:
            self.reject()
        return b""

    def _route(self):
        if self.header == b"assistant to=user":
            self.state = "user"
        elif self.header in (b"assistant to=self", b"assistant to=commentary"):
            self.state = "intermediate"
        else:
            self.reject()
        self.header = b""

    def _visible(self, piece):
        if piece is Control.EOT:
            self.state = "ended"
            return b""
        if not isinstance(piece, bytes) or len(self.answer) + len(piece) > 65536:
            self.reject()
        self.answer.extend(piece)
        return piece

    def finish(self):
        if self.state != "ended":
            self.reject()
        try:
            text = self.answer.decode("utf-8")
        except UnicodeDecodeError:
            text = None
        if not text or not text.strip():
            self.reject()
        return text


def check_prompt(ids):
    """Check post-tokenization BOS count for a rendered text-only prompt."""
    if not ids or ids[0] != 200000 or ids.count(200000) != 1:
        raise ValueError("expected exactly one leading BOS")


def check_public_output(pieces, ordinary, chunks):
    """Compare synthetic probe output without including model text in errors."""
    turn = Turn()
    for piece in pieces:
        turn.feed(piece)
    expected = turn.finish()
    if ordinary != expected or "".join(chunks) != expected:
        raise ValueError("public Glimmer output differs from user segment")


class PublicTrace:
    """Online check for synthetic text-only probe events in observed order.

    Call generated before forwarding each raw piece, emitted at the actual
    public sink, and complete only after a successful terminal response.
    Delayed sanitizer flushes are allowed. This cannot infer timing from
    a final transcript. Use cancel on failure and never commit its output.
    """
    def __init__(self):
        self._turn = Turn()
        self._sent = 0
        self._closed = False

    def _active(self):
        if self._closed:
            raise InvalidTurn()

    def _fail(self):
        self._closed = True
        self._turn.reject()

    def generated(self, piece):
        self._active()
        try:
            self._turn.feed(piece)
        except InvalidTurn:
            self._closed = True
            raise

    def emitted(self, text):
        self._active()
        if not isinstance(text, str) or len(text) > 65536:
            self._fail()
        try:
            data = text.encode("utf-8")
        except UnicodeEncodeError:
            data = None
        if data is None or not self._turn.answer.startswith(data, self._sent):
            self._fail()
        self._sent += len(data)

    def cancel(self):
        self._active()
        self._closed = True
        self._turn = Turn()
        self._sent = 0

    def complete(self, ordinary, history_answer):
        self._active()
        self._closed = True
        expected = self._turn.finish()
        if (self._sent != len(self._turn.answer) or ordinary != expected
                or history_answer != expected):
            self._fail()
