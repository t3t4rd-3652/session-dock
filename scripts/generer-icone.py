"""Génère l'icône de Session Dock : chevron de terminal « >_ » dans une bulle de conversation, sur un carré
arrondi en dégradé. Sorties : assets/icone.ico (16 à 256 px, PNG dans l'ICO), assets/icone-256.png
(icône de la fenêtre) et assets/icone.svg (même dessin, en vectoriel, pour lecture).

Rasteriseur sans dépendance (stdlib seule) : chaque forme est une fonction de distance signée, chaque
pixel est sur-échantillonné (6 x 6), d'où des bords nets à toutes les tailles. En 24 px et moins, la
bulle disparaît (illisible) : « >_ » blanc directement sur le carré.

Usage : py -I scripts/generer-icone.py [--verifier]
  --verifier : régénère en mémoire et compare aux fichiers présents (code 1 si différent).
"""

import math
import struct
import sys
import zlib
from pathlib import Path

RACINE = Path(__file__).resolve().parent.parent
TAILLES = [16, 20, 24, 32, 40, 48, 64, 128, 256]

# Palette « Atelier cuivre » (thème par défaut) : dégradé du carré, bulle, chevron.
HAUT = (0xC2, 0x62, 0x3A)
BAS = (0x7A, 0x2E, 0x18)
BULLE = (0xFF, 0xFF, 0xFF)
TRAIT = (0x8D, 0x3E, 0x22)

# Géométrie en unités d'un carré de 256.
CARRE = (8.0, 8.0, 248.0, 248.0, 56.0)  # x0, y0, x1, y1, rayon
BULLE_R = (40.0, 50.0, 216.0, 178.0, 34.0)
QUEUE = ((70.0, 170.0), (118.0, 170.0), (62.0, 214.0))
CHEVRON = ((82.0, 88.0), (122.0, 114.0), (82.0, 140.0))
SOULIGNE = (132.0, 128.0, 178.0, 146.0, 9.0)
EPAISSEUR = 19.0
# Petites tailles : « >_ » seul, plus gros.
CHEVRON_P = ((70.0, 70.0), (138.0, 128.0), (70.0, 186.0))
SOULIGNE_P = (148.0, 166.0, 210.0, 192.0, 10.0)
EPAISSEUR_P = 34.0


def d_rect_arrondi(x, y, r):
    x0, y0, x1, y1, ra = r
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    hx, hy = (x1 - x0) / 2 - ra, (y1 - y0) / 2 - ra
    qx, qy = abs(x - cx) - hx, abs(y - cy) - hy
    ext = math.hypot(max(qx, 0.0), max(qy, 0.0))
    return ext + min(max(qx, qy), 0.0) - ra


def d_segment(x, y, a, b):
    ax, ay = a
    bx, by = b
    px, py = x - ax, y - ay
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, (px * dx + py * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - dx * t, py - dy * t)


def dans_triangle(x, y, t):
    (x1, y1), (x2, y2), (x3, y3) = t
    s = lambda ax, ay, bx, by: (x - bx) * (ay - by) - (ax - bx) * (y - by)
    d1, d2, d3 = s(x1, y1, x2, y2), s(x2, y2, x3, y3), s(x3, y3, x1, y1)
    neg = d1 < 0 or d2 < 0 or d3 < 0
    pos = d1 > 0 or d2 > 0 or d3 > 0
    return not (neg and pos)


def couleur_point(x, y, petit):
    """Couleur RGBA (non prémultipliée) au point (x, y) du carré de 256, ou None si transparent."""
    if d_rect_arrondi(x, y, CARRE) > 0:
        return None
    t = (y - CARRE[1]) / (CARRE[3] - CARRE[1])
    fond = tuple(HAUT[i] + (BAS[i] - HAUT[i]) * t for i in range(3))
    if petit:
        c = CHEVRON_P
        trait = min(d_segment(x, y, c[0], c[1]), d_segment(x, y, c[1], c[2])) <= EPAISSEUR_P / 2
        if trait or d_rect_arrondi(x, y, SOULIGNE_P) <= 0:
            return BULLE
        return fond
    bulle = d_rect_arrondi(x, y, BULLE_R) <= 0 or dans_triangle(x, y, QUEUE)
    if not bulle:
        return fond
    c = CHEVRON
    trait = min(d_segment(x, y, c[0], c[1]), d_segment(x, y, c[1], c[2])) <= EPAISSEUR / 2
    if trait or d_rect_arrondi(x, y, SOULIGNE) <= 0:
        return TRAIT
    return BULLE


def rendre(n):
    """Image n x n en RGBA 8 bits (octets), sur-échantillonnée 6 x 6, alpha non prémultiplié."""
    ss = 6
    petit = n <= 24
    k = 256.0 / n
    out = bytearray()
    for py in range(n):
        for px in range(n):
            r = g = b = a = 0.0
            for sy in range(ss):
                for sx in range(ss):
                    c = couleur_point((px + (sx + 0.5) / ss) * k, (py + (sy + 0.5) / ss) * k, petit)
                    if c is not None:
                        r, g, b, a = r + c[0], g + c[1], b + c[2], a + 1
            if a == 0:
                out += b"\0\0\0\0"
            else:
                out += bytes((round(r / a), round(g / a), round(b / a), round(255 * a / (ss * ss))))
    return bytes(out)


def png(n, rgba):
    def bloc(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    brut = b"".join(b"\0" + rgba[y * n * 4:(y + 1) * n * 4] for y in range(n))
    return (b"\x89PNG\r\n\x1a\n" + bloc(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0))
            + bloc(b"IDAT", zlib.compress(brut, 9)) + bloc(b"IEND", b""))


def ico(images):
    """ICO dont chaque entrée est un PNG (admis par Windows Vista et suivants)."""
    tete = struct.pack("<HHH", 0, 1, len(images))
    entrees, donnees = b"", b""
    decalage = 6 + 16 * len(images)
    for n, p in images:
        d = 0 if n >= 256 else n
        entrees += struct.pack("<BBBBHHII", d, d, 0, 0, 1, 32, len(p), decalage + len(donnees))
        donnees += p
    return tete + entrees + donnees


def hexa(c):
    return "#%02X%02X%02X" % c


def svg():
    c = CHEVRON
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">
  <!-- Source lisible de l'icône ; l'ICO et le PNG sont rendus par scripts/generer-icone.py -->
  <defs><linearGradient id="f" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="{hexa(HAUT)}"/><stop offset="1" stop-color="{hexa(BAS)}"/></linearGradient></defs>
  <rect x="{CARRE[0]}" y="{CARRE[1]}" width="{CARRE[2]-CARRE[0]}" height="{CARRE[3]-CARRE[1]}" rx="{CARRE[4]}" fill="url(#f)"/>
  <rect x="{BULLE_R[0]}" y="{BULLE_R[1]}" width="{BULLE_R[2]-BULLE_R[0]}" height="{BULLE_R[3]-BULLE_R[1]}" rx="{BULLE_R[4]}" fill="{hexa(BULLE)}"/>
  <polygon points="{' '.join(f'{x},{y}' for x, y in QUEUE)}" fill="{hexa(BULLE)}"/>
  <polyline points="{' '.join(f'{x},{y}' for x, y in c)}" fill="none" stroke="{hexa(TRAIT)}" stroke-width="{EPAISSEUR}" stroke-linecap="round" stroke-linejoin="round"/>
  <rect x="{SOULIGNE[0]}" y="{SOULIGNE[1]}" width="{SOULIGNE[2]-SOULIGNE[0]}" height="{SOULIGNE[3]-SOULIGNE[1]}" rx="{SOULIGNE[4]}" fill="{hexa(TRAIT)}"/>
</svg>
"""


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    verifier = "--verifier" in sys.argv[1:]
    images = [(n, png(n, rendre(n))) for n in TAILLES]
    sorties = {
        RACINE / "assets" / "icone.ico": ico(images),
        RACINE / "assets" / "icone-256.png": dict(images)[256],
        RACINE / "assets" / "icone.svg": svg().encode("utf-8"),
    }
    ecarts = 0
    for chemin, octets in sorties.items():
        if verifier:
            lu = chemin.read_bytes() if chemin.exists() else None
            if lu is not None and chemin.suffix == ".svg":
                lu = lu.replace(b"\r\n", b"\n")  # extraction git en CRLF (core.autocrlf)
            ok = lu == octets
            print(f"{'identique' if ok else 'DIFFÉRENT'} : {chemin.relative_to(RACINE)}")
            ecarts += not ok
        else:
            chemin.parent.mkdir(exist_ok=True)
            chemin.write_bytes(octets)
            print(f"écrit : {chemin.relative_to(RACINE)} ({len(octets)} octets)")
    return 1 if ecarts else 0


if __name__ == "__main__":
    sys.exit(main())
