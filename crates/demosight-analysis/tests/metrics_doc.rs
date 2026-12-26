//! AC1 documentation coverage check. Uses only relative paths so it works
//! from the workspace root and from Cargo's test working directory.
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    let mut cur = std::env::current_dir().unwrap();
    for _ in 0..8 {
        if cur.join("docs").join("metrics.md").exists() {
            return cur;
        }
        if let Some(parent) = cur.parent() {
            cur = parent.to_path_buf();
        } else {
            break;
        }
    }
    panic!(
        "docs/metrics.md not found from {:?}",
        std::env::current_dir()
    );
}

#[test]
fn metrics_doc_coverage() {
    let root = repo_root();
    let doc_path = root.join("docs").join("metrics.md");
    let doc = std::fs::read_to_string(&doc_path).expect("docs/metrics.md must exist");
    let metrics = [
        "准星放置",
        "反应时间",
        "急停",
        "压枪",
        "命中部位",
        "对枪胜负原因",
        "道具效果",
        "补枪与交换",
        "经济决策",
        "走位",
    ];
    let required_terms = ["定义", "公式", "单位", "阈值", "数据来源", "已知局限"];
    let lines: Vec<&str> = doc.lines().collect();
    for metric in metrics {
        let heading_index = lines
            .iter()
            .position(|line| line.starts_with("## ") && line.contains(metric))
            .unwrap_or_else(|| panic!("metrics.md missing metric heading: {metric}"));
        let end = lines[heading_index + 1..]
            .iter()
            .position(|line| line.starts_with("## "))
            .map(|offset| heading_index + 1 + offset)
            .unwrap_or(lines.len());
        let body = lines[heading_index..end].join("\n");
        for term in required_terms {
            assert!(
                body.contains(term),
                "metrics.md section {metric} missing required term: {term}"
            );
        }
    }
    let evidence_dir = root.join("docs").join("batches").join("C1-evidence");
    std::fs::create_dir_all(&evidence_dir).unwrap();
    let text = format!(
        "docs/metrics.md bytes={} metrics={} coverage=PASS\n",
        doc.len(),
        metrics.len()
    );
    std::fs::write(evidence_dir.join("ac1-metrics-coverage.txt"), &text).unwrap();
    println!("{text}");
}
