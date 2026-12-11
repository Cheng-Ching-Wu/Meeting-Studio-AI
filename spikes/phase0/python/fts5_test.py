"""Phase 0: SQLite FTS5 trigram tokenizer with Traditional Chinese."""
import random, sqlite3, time
db = sqlite3.connect(":memory:")
print("sqlite", sqlite3.sqlite_version)
db.execute("CREATE VIRTUAL TABLE seg USING fts5(text, tokenize='trigram')")
rows = ["大家早安，今天的會議主要討論 Meeting Studio 的第一版開發進度",
        "講者分離的部分，我們預計下週完成 pyannote 的整合測試",
        "主要風險是顯示記憶體，筆電只有 6GB",
        "結論是先完成驗證報告，再決定預設模型"]
db.executemany("INSERT INTO seg(text) VALUES (?)", [(r,) for r in rows])
for q in ["講者分離", "整合測試", "PYANNOTE", "記憶體", "會議", "風險", "6GB"]:
    if len(q) >= 3:
        hits = db.execute("SELECT text FROM seg WHERE seg MATCH ?", (f'"{q}"',)).fetchall()
        how = "MATCH"
    else:
        hits = db.execute("SELECT text FROM seg WHERE text LIKE ?", (f"%{q}%",)).fetchall()
        how = "LIKE"
    print(f"{q!r:14} {how:5} -> {len(hits)} hit(s)")
# scale: ~ 300 meetings x 1500 segments
chars = "".join(rows).replace(" ", "")
big = [("".join(random.choice(chars) for _ in range(40)),) for _ in range(450_000)]
t = time.perf_counter(); db.executemany("INSERT INTO seg(text) VALUES (?)", big); db.commit()
print(f"insert 450k segs: {time.perf_counter()-t:.1f}s")
for q, sql in [("整合測試", "SELECT count(*) FROM seg WHERE seg MATCH ?"), ("會議", "SELECT count(*) FROM seg WHERE text LIKE ?")]:
    arg = f'"{q}"' if "MATCH" in sql else f"%{q}%"
    t = time.perf_counter(); n = db.execute(sql, (arg,)).fetchone()[0]
    print(f"{q} ({'MATCH' if 'MATCH' in sql else 'LIKE'}) over 450k: {n} hits in {(time.perf_counter()-t)*1000:.0f} ms")
