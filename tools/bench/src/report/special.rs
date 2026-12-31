use super::{
    perf::{Record, Report, Special, validate_report},
    render::{escape, screenshot},
};
use crate::core::metrics::median;
use anyhow::{Context, Result, ensure};
use std::{fmt::Write, fs, path::Path};

const CPU: (&str, &str) = ("CPU %", "CPU（%）");
const MEMORY: (&str, &str) = ("Memory MB", "内存（MB）");
const GPU: [(&str, &str); 3] = [
    ("Memory MB", "进程内存（MB）"),
    ("Scratch MB", "中间纹理（MB）"),
    ("GPU ms", "每帧 GPU 耗时（ms）"),
];

fn value(record: &Record, key: &str) -> Result<f64> {
    let n = median(record.rounds.iter().filter_map(|round| round.values.get(key).copied()))
        .with_context(|| format!("专项报告缺少 {key}"))?;
    ensure!(n >= 0., "无效的 {key}");
    Ok(n)
}

fn article(html: &mut String, key: &str, title: &str, old: f64, new: f64) -> Result<()> {
    let change = if format!("{old:.2}") == format!("{new:.2}") {
        "持平".to_owned()
    } else if old == 0. {
        "—".to_owned()
    } else {
        format!("{:+.2}%", (new - old) / old * 100.).replace('-', "−")
    };
    let improved = if key == "Overlay FPS" {
        new > old
    } else {
        new < old
    };
    let class = if improved && old > 0. && change != "持平" {
        "improved"
    } else {
        ""
    };
    write!(html, "<article><h3>{title}<em class='{class}'>{change}</em></h3>")?;
    for (row, n) in [("old", old), ("new", new)] {
        let width = n / old.max(new).max(f64::EPSILON) * 100.;
        let mut number = format!("{n:.2}");
        if let Some(i) = number.find('.').filter(|&i| i > 3) {
            number.insert(i - 3, ',');
        }
        write!(
            html,
            "<div class='row {row}'><div class='track'><i style='width:{width:.4}%'></i></div><strong>{number}</strong></div>"
        )?;
    }
    html.push_str("</article>");
    Ok(())
}

fn chart(base: &Report, candidate: &Report) -> Result<String> {
    validate_report(base)?;
    validate_report(candidate)?;
    fn first(r: &Report) -> Result<&Record> {
        r.get(Special::MixedDanmaku.name()).context("缺少混合弹幕专项")
    }
    let a = first(base)?;
    let b = first(candidate)?;
    let runs = a.rounds.len();
    let env = &a.conditions["environment"];
    let mut body = String::new();
    for (scene, title, metrics) in [
        (
            Special::MixedDanmaku,
            "万条混合弹幕",
            [CPU, MEMORY, ("Overlay FPS", "弹幕重绘（FPS）")],
        ),
        (
            Special::Comments,
            "万条评论滚动",
            [CPU, MEMORY, ("CPU ms/step", "每步 CPU 耗时（ms）")],
        ),
        (Special::SrGeneral, "通用超分 · 质量（ArtCNN C4F16）", GPU),
        (Special::SrAnime, "番剧超分 · 质量（Anime4K M）", GPU),
    ] {
        let name = scene.name();
        let x = base.get(name).with_context(|| format!("基线缺少 {name}"))?;
        let y = candidate.get(name).with_context(|| format!("候选缺少 {name}"))?;
        ensure!(x.conditions == y.conditions, "{name} 两版测试条件不同");
        for (record, reference) in [(x, a), (y, b)] {
            ensure!(
                record.version == reference.version
                    && record.commit == reference.commit
                    && record.rounds.len() == runs
                    && record.conditions["environment"] == *env
                    && record.conditions["power"] == "AC"
                    && record.conditions["fixture"] == 1,
                "{name} 版本、轮数或测试条件与合成图不符"
            );
        }
        write!(body, "<section class='special'><h2>{title}</h2>")?;
        for (key, label) in metrics {
            article(&mut body, key, label, value(x, key)?, value(y, key)?)?;
        }
        body.push_str("</section>");
    }
    Ok(format!(
        include_str!("special.html"),
        common = include_str!("chart.css"),
        css = include_str!("special.css"),
        old = escape(&a.version),
        new = escape(&b.version),
        chip = escape(env["chip"].as_str().context("缺少芯片型号")?),
        gb = env["memory_bytes"].as_u64().context("缺少内存容量")? >> 30,
        os = escape(env["os_version"].as_str().context("缺少系统版本")?),
        before = value(a, "Drawn cues")?,
        after = value(b, "Drawn cues")?,
        runs = runs,
        body = body,
    ))
}

pub(super) fn export(base: &Report, candidate: &Report, dir: &Path) -> Result<()> {
    let html = chart(base, candidate)?;
    let temp = tempfile::tempdir()?;
    screenshot(temp.path(), &html, 1011)?;
    fs::create_dir_all(dir)?;
    fs::write(dir.join("benchmark-combined.html"), html)?;
    let png = dir.join("benchmark-combined.png");
    fs::copy(temp.path().join("benchmark.png"), &png)?;
    println!("{}", png.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chart_requires_complete_matched_runs() -> Result<()> {
        let report = || -> Result<Report> {
            let mut data = Report::new();
            for name in ["mixed-danmaku", "comments", "sr-general", "sr-anime"] {
                let record = serde_json::from_value(json!({
                    "version": "preview", "commit": "123", "time": "today",
                    "conditions": {
                        "fixture": 1, "power": "AC",
                        "environment": {"chip":"M5", "memory_bytes":17179869184_u64, "os_version":"26"}
                    },
                    "rounds": [{"values":{
                        "CPU %": 12, "Memory MB": 125, "Overlay FPS": 60, "Drawn cues": 8000,
                        "CPU ms/step": 2, "Scratch MB": 10, "GPU ms": 5
                    }}]
                }))?;
                data.insert(name.into(), record);
            }
            Ok(data)
        };
        let base = report()?;
        let mut candidate = report()?;
        assert_eq!(chart(&base, &candidate)?.matches("<article>").count(), 12);
        candidate.get_mut("comments").unwrap().conditions["power"] = json!("battery");
        assert!(chart(&base, &candidate).is_err());
        candidate.remove("comments");
        assert!(chart(&base, &candidate).is_err());
        Ok(())
    }
}
