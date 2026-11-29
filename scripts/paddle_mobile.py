"""Optional local PaddleOCR mobile service for NovaStars."""
import argparse
import base64
import binascii
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import time


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--benchmark", type=Path, nargs="+", metavar="IMAGE")
    args = parser.parse_args()

    from paddleocr import PaddleOCR

    engine = PaddleOCR(
        text_detection_model_name="PP-OCRv5_mobile_det",
        text_recognition_model_name="PP-OCRv5_mobile_rec",
        device="cpu",
        cpu_threads=2,
        use_doc_orientation_classify=False,
        use_doc_unwarping=False,
        use_textline_orientation=False,
    )

    def recognize(path):
        return "\n".join(text for result in engine.predict(str(path))
                         for text in result.json["res"]["rec_texts"])

    if args.benchmark:
        for path in args.benchmark:
            start = time.perf_counter()
            text = recognize(path)
            print(json.dumps({"image": path.name, "seconds": time.perf_counter() - start, "text": text}))
        return

    class Handler(BaseHTTPRequestHandler):
        def reply(self, status, payload):
            body = json.dumps(payload).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            if self.path != "/ocr":
                self.reply(404, {"error": "No such endpoint"})
                return
            self.connection.settimeout(10)
            try:
                size = int(self.headers.get("Content-Length", "0"))
                if not 0 < size <= 5_600_000:
                    raise ValueError
                request = json.loads(self.rfile.read(size))
                image = base64.b64decode(request["base64_image"], validate=True)
                if len(image) > 4 * 1024 * 1024 or not image.startswith(b"\x89PNG\r\n\x1a\n"):
                    raise ValueError
                from PIL import Image
                import io
                with Image.open(io.BytesIO(image)) as decoded:
                    if decoded.width * decoded.height > 7_000_000:
                        raise ValueError
                    decoded.verify()
            except (ValueError, KeyError, TypeError, binascii.Error, OSError):
                self.reply(400, {"error": "Send one PNG image within the size limits"})
                return

            try:
                with TemporaryDirectory(prefix="novastars-ocr-") as temp:
                    path = Path(temp) / "snip.png"
                    path.write_bytes(image)
                    text = recognize(path)
                self.reply(200, {"text": text})
            except (RuntimeError, ValueError, OSError, KeyError, TypeError):
                self.reply(500, {"error": "Mobile OCR failed"})

    with HTTPServer(("127.0.0.1", args.port), Handler) as server:
        print(f"NovaStars PaddleOCR at http://127.0.0.1:{args.port}", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
