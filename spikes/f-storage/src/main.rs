use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS space(
    id INTEGER PRIMARY KEY,
    title TEXT,
    layout TEXT NOT NULL CHECK(layout IN ('pages', 'canvas'))
);
CREATE TABLE IF NOT EXISTS stroke(
    id INTEGER PRIMARY KEY,
    space_id INTEGER NOT NULL REFERENCES space(id),
    color INTEGER NOT NULL,
    width REAL NOT NULL,
    points BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS stroke_space ON stroke(space_id);
INSERT OR IGNORE INTO meta VALUES ('count', 0);
INSERT OR IGNORE INTO space VALUES (1, 'Bench', 'pages');
";

struct Stroke {
    color: u32,
    width: f32,
    points: Vec<[f32; 3]>,
}

fn random_stroke(rng: &mut fastrand::Rng) -> Stroke {
    let n = rng.usize(20..80);
    let (mut x, mut y) = (rng.f32() * 800.0, rng.f32() * 20000.0);
    let points = (0..n)
        .map(|_| {
            x += rng.f32() * 6.0 - 3.0;
            y += rng.f32() * 6.0 - 3.0;
            [x, y, 0.5]
        })
        .collect();
    Stroke {
        color: 0x1c1917,
        width: 2.0,
        points,
    }
}

fn encode(points: &[[f32; 3]]) -> Vec<u8> {
    points
        .iter()
        .flatten()
        .flat_map(|f| f.to_le_bytes())
        .collect()
}

fn decode(bytes: &[u8]) -> Vec<[f32; 3]> {
    bytes
        .chunks_exact(12)
        .map(|c| {
            let f = |i: usize| f32::from_le_bytes(c[i..i + 4].try_into().unwrap());
            [f(0), f(4), f(8)]
        })
        .collect()
}

fn open(path: &Path, synchronous: &str) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "synchronous", synchronous)
        .unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn
}

fn insert(conn: &Connection, s: &Stroke) {
    conn.execute(
        "INSERT INTO stroke(space_id, color, width, points) VALUES (1, ?1, ?2, ?3)",
        params![s.color, s.width, encode(&s.points)],
    )
    .unwrap();
}

fn load(conn: &Connection) -> Vec<Stroke> {
    let mut stmt = conn
        .prepare_cached("SELECT color, width, points FROM stroke WHERE space_id = 1")
        .unwrap();
    stmt.query_map([], |r| {
        Ok(Stroke {
            color: r.get(0)?,
            width: r.get(1)?,
            points: decode(&r.get::<_, Vec<u8>>(2)?),
        })
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

fn pct(xs: &mut [f64], p: f64) -> f64 {
    xs.sort_by(f64::total_cmp);
    xs[((xs.len() - 1) as f64 * p).round() as usize]
}

fn fresh(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", p.display()));
    }
    p
}

fn bench(dir: &Path) {
    let mut rng = fastrand::Rng::with_seed(7);
    let strokes: Vec<Stroke> = (0..10_000).map(|_| random_stroke(&mut rng)).collect();
    let total_points: usize = strokes.iter().map(|s| s.points.len()).sum();
    println!("strokes=10000 points={total_points}");

    for synchronous in ["NORMAL", "FULL"] {
        let mut bulk = vec![];
        let mut loads = vec![];
        let mut per_commit = vec![];
        let mut size = 0;
        for round in 0..5 {
            let path = fresh(dir, &format!("bench-{synchronous}.db"));
            let mut conn = open(&path, synchronous);

            let t = Instant::now();
            let tx = conn.transaction().unwrap();
            for s in &strokes {
                insert(&tx, s);
            }
            tx.commit().unwrap();
            bulk.push(t.elapsed().as_secs_f64() * 1000.0);

            for s in strokes.iter().take(200) {
                let t = Instant::now();
                let tx = conn.transaction().unwrap();
                insert(&tx, s);
                tx.commit().unwrap();
                per_commit.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            conn.pragma_update(None, "wal_checkpoint", "TRUNCATE")
                .unwrap();
            drop(conn);
            size = std::fs::metadata(&path).unwrap().len();

            let conn = open(&path, synchronous);
            let t = Instant::now();
            let loaded = load(&conn);
            loads.push(t.elapsed().as_secs_f64() * 1000.0);
            let loaded_points: usize = loaded.iter().map(|s| s.points.len()).sum();
            assert_eq!(loaded.len(), 10_200, "round {round} loaded every stroke");
            assert!(
                loaded_points > total_points,
                "round {round} decoded every point"
            );
            assert!(loaded.iter().all(|s| s.color == 0x1c1917 && s.width == 2.0));
        }
        println!(
            "synchronous={synchronous} bulk-save-10k-ms median={:.1} range={:.1}..{:.1} | load-10k-ms median={:.1} range={:.1}..{:.1} | one-stroke-commit-ms p50={:.3} p99={:.3} max={:.3} | file-mb={:.1}",
            pct(&mut bulk, 0.5),
            pct(&mut bulk, 0.0),
            pct(&mut bulk, 1.0),
            pct(&mut loads, 0.5),
            pct(&mut loads, 0.0),
            pct(&mut loads, 1.0),
            pct(&mut per_commit, 0.5),
            pct(&mut per_commit, 0.99),
            pct(&mut per_commit, 1.0),
            size as f64 / 1_048_576.0
        );
    }
}

fn writer(path: &Path) {
    let mut conn = open(path, "NORMAL");
    let mut rng = fastrand::Rng::new();
    let mut committed: i64 = conn
        .query_row("SELECT v FROM meta WHERE k = 'count'", [], |r| r.get(0))
        .unwrap();
    loop {
        let tx = conn.transaction().unwrap();
        let batch = rng.usize(1..20);
        for _ in 0..batch {
            insert(&tx, &random_stroke(&mut rng));
        }
        tx.execute(
            "UPDATE meta SET v = v + ?1 WHERE k = 'count'",
            params![batch as i64],
        )
        .unwrap();
        tx.commit().unwrap();
        committed += batch as i64;
        println!("{committed}");
    }
}

fn crash_test(dir: &Path, runs: usize) {
    let path = fresh(dir, "crash.db");
    drop(open(&path, "NORMAL"));
    let exe = std::env::current_exe().unwrap();
    let mut rng = fastrand::Rng::with_seed(11);
    let mut failures = 0;
    let mut lost_acknowledged = 0;
    for run in 0..runs {
        let mut child = Command::new(&exe)
            .arg("writer")
            .arg(&path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut last = 0i64;
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(l) => last = l.trim().parse().unwrap_or(last),
                    Err(_) => break,
                }
            }
            last
        });
        std::thread::sleep(Duration::from_millis(rng.u64(20..400)));
        child.kill().unwrap();
        child.wait().unwrap();
        let acknowledged = reader.join().unwrap();

        let conn = Connection::open(&path).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM stroke", [], |r| r.get(0))
            .unwrap();
        let meta: i64 = conn
            .query_row("SELECT v FROM meta WHERE k = 'count'", [], |r| r.get(0))
            .unwrap();
        let ok = integrity == "ok" && rows == meta;
        if !ok {
            failures += 1;
            println!("run {run} FAILED integrity={integrity} rows={rows} meta={meta}");
        }
        if rows < acknowledged {
            lost_acknowledged += 1;
            println!("run {run} lost acknowledged commits rows={rows} acknowledged={acknowledged}");
        }
    }
    let conn = Connection::open(&path).unwrap();
    let rows: i64 = conn
        .query_row("SELECT count(*) FROM stroke", [], |r| r.get(0))
        .unwrap();
    println!(
        "crash-runs={runs} integrity-or-atomicity-failures={failures} runs-that-lost-acknowledged-commits={lost_acknowledged} final-rows={rows}"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::env::temp_dir().join("flumen-f-storage");
    std::fs::create_dir_all(&dir).unwrap();
    match args.get(1).map(String::as_str) {
        Some("writer") => writer(Path::new(&args[2])),
        Some("crash") => crash_test(&dir, args.get(2).map_or(100, |n| n.parse().unwrap())),
        _ => bench(&dir),
    }
}
