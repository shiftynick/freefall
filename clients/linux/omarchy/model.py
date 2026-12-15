"""Check real, local vision inference through Freefall's streaming provider. Never execute output."""

import asyncio
import os
import re
import socket
import subprocess
import sys
import tempfile
from io import BytesIO
from pathlib import Path

if (
    Path(__file__) != Path("/lab/model.py")
    or any(Path(p).exists() for p in ("/run/user", "/dev/input", "/dev/snd"))
    or {name for _, name in socket.if_nameindex()} != {"lo"}
):
    raise SystemExit("Use the isolated Omarchy lab")

import httpx  # noqa: E402
from PIL import Image  # noqa: E402

from freefall.config import Config  # noqa: E402
from freefall.providers import Frame, Message, get_provider  # noqa: E402
from freefall.providers._http import aclose_all  # noqa: E402

MODEL = "SmolVLM-256M-Instruct-Q8_0.gguf"
URL = "http://127.0.0.1:19433"
PATHS = ["/tmp/model-a.jpg", "/tmp/model-b.jpg"]


def samples() -> list[Frame]:
    paths = sys.argv[1:]
    if paths:
        if (
            paths != PATHS
            or os.getenv("OFALL_LAB") != "1"
            or os.getenv("XDG_RUNTIME_DIR") != "/run/ofall"
            or os.getenv("WAYLAND_DISPLAY") != "wayland-2"
        ):
            raise SystemExit("Expected the two disposable portal fixtures")
    elif os.getenv("OFALL_MODEL_LAB") != "1":
        raise SystemExit("Use the isolated model launcher")
    frames = []
    for index, color in enumerate(("#1174e9", "#dd3255")):
        if paths:
            jpeg = Path(paths[index]).read_bytes()
        else:
            buf = BytesIO()
            Image.new("RGB", (344, 544), color=color).save(buf, "JPEG")
            jpeg = buf.getvalue()
        with Image.open(BytesIO(jpeg)) as image:
            frames.append(Frame(jpeg, image.width, image.height, t=0, seq=index + 1))
    return frames


async def check(server: subprocess.Popen, frames: list[Frame]) -> None:
    async with httpx.AsyncClient(trust_env=False, timeout=1) as http:
        for _ in range(200):
            if server.poll() is not None:
                raise RuntimeError("llama-server exited during startup")
            try:
                if (await http.get(f"{URL}/health")).status_code == 200:
                    break
            except httpx.TransportError:
                pass
            await asyncio.sleep(0.1)
        else:
            raise TimeoutError("llama-server failed to start")

    cfg = Config(base_urls={"openai-compatible": f"{URL}/v1"})
    if cfg.base_url("openai-compatible") != f"{URL}/v1" or cfg.api_key("openai-compatible"):
        raise RuntimeError("This test only accepts the private, keyless llama-server")
    provider = get_provider("openai-compatible:smolvlm", cfg)
    # Same request for both images. No file name, reference answer or prior
    # conversation is sent. Model text is never submitted as an action.
    prompt = Message("user", "What is the main color of the image, blue or red? Answer in one word.")
    try:
        for frame, color in zip(frames, ("blue", "red"), strict=True):
            chunks = [text async for text in provider.stream([prompt], images=[frame], max_tokens=12)]
            output = "".join(chunks).strip().lower()
            if not re.fullmatch(rf"{color}[.!]?", output):
                raise RuntimeError(f"SmolVLM did not identify the {color} fixture")
            timing = provider.timing
            if timing.first_token_at is None or not timing.input_tokens or not timing.output_tokens:
                raise RuntimeError("Missing token or usage events from the local vision server")
            elapsed = timing.first_token_at - timing.request_start
            print(f"SmolVLM identified frame {frame.seq} as {color} (first token in {elapsed:.2f}s)", flush=True)
    finally:
        await aclose_all()


def main() -> None:
    frames = samples()
    subprocess.run(["sha256sum", "-c", "--strict", "--quiet", "/lab/model.sha256"], cwd="/model", check=True)
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        subprocess.run(["tar", "-xzf", "/model/llama-b13356-bin-ubuntu-x64.tar.gz"], cwd=tmp, check=True)
        runtime = Path(tmp) / "llama-b13356"
        args = [str(runtime / "llama-server"), "-m", f"/model/{MODEL}", "--mmproj", f"/model/mmproj-{MODEL}"]
        args += ["--alias", "smolvlm", "--device", "none", "--no-mmproj-offload", "--offline", "--no-ui", "--no-warmup"]
        args += ["-t", "2", "-tb", "2", "--threads-http", "1", "--parallel", "1", "-c", "1024"]
        args += ["--host", "127.0.0.1", "--port", "19433", "--seed", "1", "-lv", "1"]
        env = {"PATH": "/usr/bin", "HOME": tmp, "LD_LIBRARY_PATH": str(runtime), "OMP_NUM_THREADS": "2"}
        server = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL)
        try:
            asyncio.run(asyncio.wait_for(check(server, frames), 45))
        finally:
            server.terminate()
            try:
                server.wait(timeout=3)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()


if __name__ == "__main__":
    main()
