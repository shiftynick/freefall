"""A two-choice decision and a reproducible offline check with no desktop actions."""

import asyncio
import os
from pathlib import Path

from model import URL, local_server, wait_ready

from freefall.providers import Message
from freefall.providers._http import aclose_all
from freefall.providers.openai_compatible import OpenAICompatibleProvider


class Triage(OpenAICompatibleProvider):
    def __init__(self):
        super().__init__("triage", None, f"{URL}/v1")

    def payload(self, *args):
        payload = super().payload(*args)
        payload.update(temperature=0, grammar='root ::= "Billing" | "Shipping"')
        return payload

    async def classify(self, message):
        request = [
            Message(
                "system",
                "Classify each customer support ticket. Shipping handles deliveries, parcels, tracking and missing "
                "orders. Billing handles charges, receipts, invoices and refunds. Reply only with the department.",
            ),
            Message("user", f"Ticket: {message}\nDepartment:"),
        ]
        parts = [part async for part in self.stream(request, max_tokens=16)]
        if not self.timing.input_tokens or not self.timing.output_tokens:
            raise RuntimeError("Missing local model usage")
        answer = "".join(parts)
        if answer not in ("Billing", "Shipping"):
            raise ValueError("Unknown department or extra model text")
        return answer


async def score(server):
    # A development sample, including the four GUI cases. Exercise the
    # same serving path, keeping all reference answers out of the requests.
    cases = [
        ("I was charged twice for the same item.", "Billing"),
        ("My parcel has not arrived yet.", "Shipping"),
        ("My invoice is wrong.", "Billing"),
        ("Where is my package?", "Shipping"),
        ("I need a copy of my invoice.", "Billing"),
        ("My tracking number is not working.", "Shipping"),
        ("There is a duplicate charge on my bank statement.", "Billing"),
        ("Why was I charged an extra $10?", "Billing"),
        ("My order never arrived.", "Shipping"),
        ("My package was delivered to the wrong address.", "Shipping"),
        ("I need a receipt.", "Billing"),
        ("What is the expected delivery date?", "Shipping"),
        ("The courier lost my parcel.", "Shipping"),
        ("How do I get my money back?", "Billing"),
        ("Where is the nearest pickup location?", "Shipping"),
        ("I was billed twice.", "Billing"),
        ("I have not received my order.", "Shipping"),
        ("My credit card was declined.", "Billing"),
        ("I want to change my delivery address.", "Shipping"),
        ("The invoice has a typo.", "Billing"),
    ]
    await wait_ready(server)
    model = Triage()
    correct = 0
    try:
        for message, expected in cases:
            actual = await model.classify(message)
            if actual == expected:
                correct += 1
            else:
                print(f"{message} — expected {expected}, got {actual}", flush=True)
    finally:
        await aclose_all()
    print(f"Correct departments on synthetic messages: {correct}/{len(cases)}", flush=True)


if __name__ == "__main__":
    if Path(__file__) != Path("/lab/routing.py") or os.getenv("OFALL_MODEL_LAB") != "1":
        raise SystemExit("Use the isolated model launcher")
    with local_server(tasks=True) as server:
        asyncio.run(asyncio.wait_for(score(server), 45))
