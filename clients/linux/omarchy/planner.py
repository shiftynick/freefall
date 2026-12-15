"""Plan one request in the disposable ticket workspace. Never execute model text."""

import re
from dataclasses import dataclass

from routing import Triage

from freefall.providers import Message

NEEDED = {"inspect": ("inbox",), "route": ("inbox", "drafts"), "manual": ("drafts",)}
EXAMPLES = (
    ("Classify this ticket", "inspect"),
    ("Draft the next 3 tickets", "route"),
    ("Draft ticket ID in Billing", "manual"),
    ("Draft all 4 tickets", "route"),
    ("Draft ticket ID in Shipping", "manual"),
    ("Draft the next ticket", "route"),
    ("Classify the current ticket", "inspect"),
)


@dataclass(frozen=True)
class Plan:
    kind: str
    count: int = 1
    number: str = ""
    department: str = ""


class _Planner(Triage):
    def payload(self, *args):
        payload = super().payload(*args)
        payload["grammar"] = 'root ::= "inspect" | "route" | "manual"'
        return payload

    async def intent(self, text: str) -> str:
        messages = [
            Message(
                "system",
                "Return one label for the user's instruction. inspect: classify the current ticket. "
                "route: draft the next tickets. manual: draft by ID and department.",
            )
        ]
        for instruction, kind in EXAMPLES:
            messages.extend((Message("user", instruction), Message("assistant", kind)))
        # Only the caller's original digits can reach the draft field.
        messages.append(Message("user", re.sub(r"[0-9]{4}", "ID", text)))
        pieces = [part async for part in self.stream(messages, max_tokens=8)]
        if not self.timing.input_tokens or not self.timing.output_tokens:
            raise ValueError("Missing local planner response")
        if not all(isinstance(part, str) for part in pieces):
            raise ValueError("Invalid planner response")
        return "".join(pieces)


def _parse(kind: str, text: str) -> Plan:
    # A constrained model must choose a label even for unsupported requests.
    # Require the *entire* instruction to authorize the exact operation.
    if kind == "inspect" and re.fullmatch(r"(classify|categorize) (this|the current) ticket", text):
        return Plan(kind)
    if kind == "route":
        if text in ("draft the next ticket", "draft next ticket"):
            return Plan(kind)
        if text == "draft all 4 tickets":
            return Plan(kind, count=4)
        batch = re.fullmatch(
            r"(?:draft|prepare drafts for|create drafts for) (?:(?:the )?next )?(?:1 ticket|([2-4]) tickets)", text
        )
        if batch:
            return Plan(kind, count=int(batch[1] or 1))
    if kind == "manual":
        one = re.fullmatch(r"(?:draft|create a draft for) ticket ([0-9]{4}) in (billing|shipping)", text)
        if one:
            return Plan(kind, number=one[1], department=one[2].title())
    raise ValueError("Could not verify this request. Use a single supported ticket instruction.")


def _validate(kind: str, text: str, apps: frozenset[str]) -> Plan:
    if kind not in NEEDED:
        raise ValueError("Invalid planner response")
    result = _parse(kind, text)
    if not apps.issuperset(NEEDED[kind]):
        raise ValueError("This request needs access to " + " and ".join(NEEDED[kind]))
    return result


async def plan(text: str, apps: frozenset[str]) -> Plan:
    if not isinstance(text, str) or len(text) > 120 or not text.isascii() or not text.isprintable():
        raise ValueError("Enter one short ticket instruction")
    if not apps or not apps.issubset({"inbox", "drafts"}):
        raise ValueError("Choose only Inbox or Drafts")
    text = " ".join(text.lower().split()).removeprefix("please ").removesuffix(".")
    if not text:
        raise ValueError("Enter a ticket instruction")
    kind = await _Planner().intent(text.capitalize())
    return _validate(kind, text, apps)
