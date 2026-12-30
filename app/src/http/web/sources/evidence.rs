//! Operator-only view of the same per-object evidence as the CLI.
use super::*;

fn provider(row: &Value) -> &'static str {
    source(row["provider"].as_str().unwrap_or_default())
}
fn text(value: &Value) -> String {
    value.as_str().map(esc).unwrap_or_else(|| "—".into())
}
impl Page<'_> {
    pub(in crate::http::web) fn evidence_page(&self, db: &Connection, n: i64) -> Api<String> {
        if !(1..=999999999).contains(&n) {
            return Err(Failure::missing("unknown catalogue object".into()));
        }
        let wide = catalogue::authorized_preferences()?;
        let report = crate::catalogue_object::find(db, wide.as_ref(), n as u32)
            .map_err(|_| Failure::internal())?;
        let Some(report) = report else {
            let d = catalogue::authorized(db, n)?;
            return Ok(format!(
                r#"<section class="sky-wrap"><h1>{} · NORAD {n}</h1><p>{}</p></section>{}"#,
                self.t("cat.evidence"),
                self.t("ops.empty"),
                self.sources(db, d, true)?
            ));
        };
        self.evidence_html(&report)
    }
    fn field_label(&self, key: &str) -> String {
        SECTIONS
            .iter()
            .flat_map(|(_, items)| items.iter())
            .find(|(k, _, _)| *k == key)
            .map_or_else(|| esc(key), |(_, label, _)| self.source_label(label))
    }

    fn by_site(&self, data: &Value, out: &mut String) -> Api<()> {
        let enrichment = &data["enrichment"];
        let missing = enrichment["missing"]
            .as_array()
            .ok_or_else(Failure::internal)?;
        write!(
            out,
            r#"<h2>{}</h2><p>{}</p><div class="sky-cards" id="catalogue-sites">"#,
            self.t("cat.bySite"),
            self.t("cat.viewHint")
        )
        .unwrap();
        for key in ["space-track", "spacebook", "discos", "keeptrack"] {
            let site = &enrichment["providers"][key];
            write!(out,r#"<div class="sky-item"><div class="sky-item-title"><strong><bdi>{}</bdi></strong></div>"#,source(key)).unwrap();
            match site["state"].as_str() {
                Some("present") => {
                    let audit = &enrichment["audit"][key];
                    for (group, label) in [
                        ("confirmed", "cat.filled"),
                        ("unverified", "safety.unresolved"),
                        ("native", "cat.native"),
                        ("extended", "cat.extended"),
                    ] {
                        let transfer = matches!(group, "confirmed" | "unverified");
                        let fields = if transfer {
                            &audit[group]
                        } else {
                            &site[group]
                        };
                        let fields = fields.as_object().ok_or_else(Failure::internal)?;
                        if group == "unverified" && fields.is_empty() {
                            continue;
                        }
                        let label = self.t(label);
                        if fields.is_empty() {
                            write!(out, "<small>{label} · 0</small>").unwrap();
                            continue;
                        }
                        write!(out,r#"<details class="site-fields"><summary>{label} · <strong>{}</strong></summary><ul>"#,fields.len()).unwrap();
                        for (name, entry) in fields {
                            let index = if transfer {
                                &site["filled"][name]
                            } else {
                                entry
                            };
                            let i = index.as_u64().ok_or_else(Failure::internal)? as usize;
                            let row = &data["fields"][name]["evidence"][i];
                            if !row.is_object()
                                || !row["excluded"].is_null()
                                || (transfer && entry != &row["provider"])
                            {
                                return Err(Failure::internal());
                            }
                            write!(
                                out,
                                r##"<li><a href="#claim-{}-{i}"><bdi>{}</bdi>"##,
                                esc(name),
                                self.field_label(name)
                            )
                            .unwrap();
                            if transfer {
                                write!(
                                    out,
                                    " · <bdi dir=\"ltr\">{} {} {}</bdi> · <bdi>{} {}</bdi>",
                                    provider(row),
                                    if group == "confirmed" { "→" } else { "⇢ ?" },
                                    source(key),
                                    text(&row["value"]),
                                    esc(data["fields"][name]["unit"].as_str().unwrap_or_default())
                                )
                                .unwrap();
                                if data["fields"][name]["needs_review"] == true {
                                    write!(out, " · ⚠ {}", self.t("cat.review")).unwrap();
                                }
                            } else if group != "native" {
                                write!(out, " · <bdi>{}</bdi>", provider(row)).unwrap();
                            }
                            out.push_str("</a></li>");
                        }
                        out.push_str("</ul></details>");
                    }
                    let gaps = audit["missing"].as_array().ok_or_else(Failure::internal)?;
                    if !gaps.is_empty() {
                        write!(
                            out,
                            r#"<details class="site-fields"><summary>{} · {}</summary><ul>"#,
                            self.t("cat.missing"),
                            gaps.len()
                        )
                        .unwrap();
                        for field in gaps {
                            write!(
                                out,
                                "<li><bdi>{}</bdi></li>",
                                self.field_label(field.as_str().ok_or_else(Failure::internal)?)
                            )
                            .unwrap();
                        }
                        out.push_str("</ul></details>");
                    }
                }
                Some("absent") => write!(out, "<p>{}</p>", self.t("cat.absent")).unwrap(),
                Some("quarantined") => write!(out, "<p>{}</p>", self.t("cat.isolated")).unwrap(),
                _ => return Err(Failure::internal()),
            }
            out.push_str("</div>");
        }
        out.push_str("</div>");
        if !missing.is_empty() {
            write!(
                out,
                r#"<details class="site-missing"><summary>{} · {}</summary>"#,
                self.t("cat.missing"),
                missing.len()
            )
            .unwrap();
            for (i, key) in missing.iter().enumerate() {
                if i > 0 {
                    out.push_str(" · ");
                }
                write!(
                    out,
                    "<bdi>{}</bdi>",
                    self.field_label(key.as_str().ok_or_else(Failure::internal)?)
                )
                .unwrap();
            }
            out.push_str("</details>");
        }
        Ok(())
    }
    fn evidence_html(&self, data: &Value) -> Api<String> {
        let fields = data["fields"].as_object().ok_or_else(Failure::internal)?;
        let n = data["norad_id"].as_u64().ok_or_else(Failure::internal)?;
        let mut rows = fields.iter().collect::<Vec<_>>();
        rows.sort_by_key(|(_, v)| {
            (
                v["needs_review"] != true,
                v["differs"] != true,
                v["selected_index"].is_null(),
            )
        });
        let mut out = format!(
            r#"<section class="sky-wrap sky-sources"><nav class="sky-switch"><a href="/browse?evidence=1">← {}</a><a href="/catalogue/{n}">{}</a></nav><h1><bdi>{}</bdi> · NORAD {n}</h1><h2>{}</h2><p>{}</p><div class="sky-toolbar"><strong>{} · {} / {}</strong><strong>{} · {} / {} · {}</strong></div>"#,
            self.t("cat.union"),
            self.t("cat.sources"),
            text(&data["fields"]["name"]["value"]),
            self.t("cat.evidence"),
            self.t("cat.note"),
            self.t("cat.used"),
            data["selected_fields"],
            data["selected_fields"]
                .as_u64()
                .ok_or_else(Failure::internal)?
                + data["enrichment"]["missing"]
                    .as_array()
                    .ok_or_else(Failure::internal)?
                    .len() as u64,
            self.t("cat.review"),
            data["review_fields"],
            self.t("cat.diff"),
            data["differing_fields"]
        );
        let gp = &data["gp_elements"];
        for site in ["space-track", "spacebook"] {
            let e = &gp[site]["elements"];
            if let Some(epoch) = e["epoch"].as_str() {
                let label = if gp["selected_provider"] == site {
                    self.t("cat.used")
                } else if gp["reason"] == "same_epoch_conflict" {
                    self.t("cat.review")
                } else {
                    self.t("cat.refOnly")
                };
                write!(out,r#"<div class="sky-item"><strong><bdi>{} OMM</bdi> · {label}</strong><p>{} · <bdi>{}</bdi></p><p>{} · <bdi>{}°</bdi></p></div>"#,source(site),self.t("cat.epoch"),esc(epoch),self.t("sky.incl"),e["inclination_deg"]).unwrap();
            }
        }
        let conflict = &gp["conflict"];
        if let Some(keys) = conflict["fields"].as_array() {
            let fields = keys.iter().map(text).collect::<Vec<_>>().join(", ");
            write!(
                out,
                r#"<p>{} · <bdi>{fields}</bdi></p>"#,
                self.t("cat.diff")
            )
            .unwrap();
            let same = match conflict["reference"].as_str() {
                Some("matches_track") => Some("space-track"),
                Some("matches_book") => Some("spacebook"),
                _ => None,
            };
            if let Some(site) = same {
                write!(
                    out,
                    r#"<p><bdi>CelesTrak GP = {} OMM</bdi> · {}</p>"#,
                    source(site),
                    self.t("cat.refOnly")
                )
                .unwrap();
            }
        }
        let reference = &data["public_orbit_reference"];
        if let Some(status) = reference["data_status"].as_str() {
            write!(
                out,
                r#"<div class="sky-item"><strong><bdi>CelesTrak SATCAT {}</bdi> · {}</strong><ul>"#,
                esc(status),
                self.t("cat.refOnly")
            )
            .unwrap();
            for (k, unit) in spacesafety::catalogue::fusion::ORBIT_SUMMARY_FIELDS
                .into_iter()
                .zip(["min", "°", "km", "km"])
            {
                if let Some(n) = reference["fields"][k].as_f64() {
                    write!(
                        out,
                        "<li>{} · <bdi>{n} {unit}</bdi></li>",
                        self.field_label(k)
                    )
                    .unwrap();
                }
            }
            out.push_str("</ul></div>");
        }
        if let Some(key) = data["identity_link"]["cospar_id"].as_str() {
            write!(out,r#"<p><bdi>KeepTrack · NORAD 0 → {n}</bdi> · <bdi>COSPAR {}</bdi> · Space-Track + Spacebook + CelesTrak SATCAT</p>"#,esc(key)).unwrap();
        }
        for (k, label) in [
            ("quarantine", "cat.excluded"),
            ("unused_preferences", "cat.unused"),
        ] {
            if let Some(items) = data[k].as_object() {
                for (key, val) in items {
                    write!(
                        out,
                        "<p>{} · <bdi>{}</bdi> · <bdi>{}</bdi></p>",
                        self.t(label),
                        esc(key),
                        text(val)
                    )
                    .unwrap();
                }
            }
        }
        self.by_site(data, &mut out)?;
        for (key, f) in rows {
            let entries = f["evidence"].as_array().ok_or_else(Failure::internal)?;
            let selected = f["selected_index"].as_u64().map(|i| i as usize);
            let reason = match f["reason"].as_str() {
                Some("manual") => "cat.pref",
                Some("single") => "cat.single",
                Some("priority") => "cat.priority",
                Some("paired_dimensions") => "cat.paired",
                Some("orbit_record") => "cat.orbitRow",
                Some("orbit_withheld") => "cat.orbitSkip",
                _ => "cat.excluded",
            };
            let name = self.field_label(key);
            let unit = esc(f["unit"].as_str().unwrap_or_default());
            let chosen = selected.and_then(|i| entries.get(i)).map_or("—", provider);
            let label = match f["difference"].as_str() {
                Some("same_day") => Some("cat.day"),
                Some("same_number") => Some("cat.number"),
                Some("check_dimensions") => Some("cat.axes"),
                Some("check_codes") => Some("cat.codes"),
                Some("unknown_epoch") => Some("cat.epochUnknown"),
                Some("unparsed") => Some("cat.format"),
                Some(_) => Some("cat.diff"),
                None => None,
            };
            let flag = label.map_or_else(String::new, |label| {
                format!(
                    "{} {} · ",
                    if f["needs_review"] == true {
                        "≠"
                    } else {
                        "≈"
                    },
                    self.t(label)
                )
            });
            write!(out,r#"<details class="sky-item"><summary>{flag}<strong><bdi>{name}</bdi></strong> · <bdi>{} {unit}</bdi> · <bdi>{chosen}</bdi></summary><p><bdi>{}</bdi> · {}</p><div class="sky-cards">"#,text(&f["value"]),esc(key),self.t(reason)).unwrap();
            for (i, e) in entries.iter().enumerate() {
                let status = if selected == Some(i) {
                    format!("✓ {}", self.t("cat.used"))
                } else if !e["excluded"].is_null() {
                    format!("{} · {}", self.t("cat.excluded"), text(&e["excluded"]))
                } else {
                    String::new()
                };
                write!(out,r#"<article class="sky-item" id="claim-{}-{i}" tabindex="-1"><div class="sky-item-title"><strong>{}</strong><small>{status}</small></div><p><bdi>{}</bdi></p><small><bdi>{} · {}</bdi><br><bdi>{}.{}</bdi><br>{} · <bdi>{}</bdi></small></article>"#,
                    esc(key),provider(e),text(&e["value"]),text(&e["feed"]),text(&e["path"]),text(&e["table"]),text(&e["column"]),self.t("sky.sync"),text(&e["observed_at"])).unwrap();
            }
            out.push_str("</div></details>");
            if out.len() > 2 * 1024 * 1024 {
                return Err(Failure::internal());
            }
        }
        out.push_str("</section>");
        Ok(out)
    }
}
