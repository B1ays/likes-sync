"""Trains the classifier of folders and writes packaging/components/folders-siglip2.bin.

    python train.py features.f32

features.f32: for each line of sources.csv, in its order, the 768 little-endian f32 numbers
that the picture half of SigLIP 2 B/16 makes of the picture, with the length of 1
(crates/classifier/examples/features.rs writes them). The pictures are not in the repository.
Needs numpy and scikit-learn. See README.md.
"""
import csv
import hashlib
import sys
from pathlib import Path

import numpy as np
from sklearn.linear_model import LogisticRegression
from sklearn.model_selection import StratifiedKFold, cross_val_predict

FOLDERS = ["art", "comics", "memes", "photos", "screenshots", "other"]
MODEL = "siglip2-base-patch16-224"
SCALE = 8.0  # of the features while training; the weights are written for the length of 1

here = Path(__file__).resolve().parent
with open(here / "sources.csv", encoding="utf-8", newline="") as f:
    y = np.array([row["folder"] for row in csv.DictReader(f)])
x = np.fromfile(sys.argv[1], "<f4").reshape(len(y), 768)
x = x / np.linalg.norm(x, axis=1, keepdims=True) * SCALE


def model(c):
    return LogisticRegression(C=c, max_iter=4000)


best = (0.0, 0.0)
for c in (0.03, 0.1, 0.3, 1, 3):
    folds = StratifiedKFold(5, shuffle=True, random_state=0)
    right = float((cross_val_predict(model(c), x, y, cv=folds) == y).mean())
    print(f"C {c}: {right:.3f}")
    # the simpler one unless the other is clearly better
    if right > best[0] + 0.002:
        best = (right, c)
m = model(best[1]).fit(x, y)
order = [list(m.classes_).index(f) for f in FOLDERS]
rows = np.hstack([m.coef_[order] * SCALE, m.intercept_[order, None]]).astype("<f4")
body = f"likes-sync folders 1\n{MODEL}\n{' '.join(FOLDERS)}\n".encode() + rows.tobytes()
out = here.parents[1] / "packaging" / "components" / "folders-siglip2.bin"
out.parent.mkdir(parents=True, exist_ok=True)
out.write_bytes(body + hashlib.sha256(body).digest())
print(f"C {best[1]}, {len(y)} pictures, {out.stat().st_size} bytes")
