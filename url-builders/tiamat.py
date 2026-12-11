"""
Tiamat URL builder: Python 3.8+

    from tiamat import Tiamat
    t = Tiamat("https://i.site.com", os.environ["TIAMAT_KEY"], os.environ["TIAMAT_SALT"])
    print(t.url("uploads/photo.jpg", ["rs:fill:600:400", "g:face"], "webp"))
"""
import base64
import hashlib
import hmac
import re
from typing import Optional, Sequence
from urllib.parse import quote


class Tiamat:
    def __init__(self, base: str, key_hex: str, salt_hex: str, enc_key_hex: Optional[str] = None):
        self.base = base.rstrip("/")
        self.key = bytes.fromhex(key_hex)
        self.salt = bytes.fromhex(salt_hex)
        self.enc_key = bytes.fromhex(enc_key_hex) if enc_key_hex else None

    def url(self, path: str, options: Sequence[str] = (), fmt: Optional[str] = None) -> str:
        path = path.lstrip("/")
        if self.enc_key is not None:
            source = "enc/" + self._encrypt(path)
        else:
            source = "/".join(quote(seg, safe="") for seg in path.split("/"))
            if re.match(r"^[a-z_]+:", source):
                source = "plain/" + source
        if fmt:
            source += "@" + fmt
        signed = "/" + "/".join([*options, source])
        sig = _b64(hmac.new(self.key, self.salt + signed.encode(), hashlib.sha256).digest())
        return f"{self.base}/{sig}{signed}"

    def _encrypt(self, path: str) -> str:
        from cryptography.hazmat.primitives.ciphers.aead import AESGCM

        data = path.encode()
        nonce = hmac.new(self.enc_key, b"tiamat-path-nonce\0" + data, hashlib.sha256).digest()[:12]
        return _b64(nonce + AESGCM(self.enc_key).encrypt(nonce, data, None))


def _b64(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()
