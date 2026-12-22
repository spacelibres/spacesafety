//! Only commit derived data for published source snapshots, never for staged pages.
use super::{Cycle, Endpoint, Group, Settings, Source, discos, space_track};
use crate::{Result, classify, master};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) struct Config<'a> {
    settings: &'a Settings,
    rebuild: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    Ingest,
    Classify,
    Master,
}
#[derive(Default)]
struct Tasks {
    ingest: bool,
    classify: bool,
    master: bool,
}
impl Tasks {
    fn include(&mut self, endpoint: Endpoint) {
        use space_track::Feed;
        match endpoint {
            Endpoint::Track(Feed::Gp | Feed::Satcat)
            | Endpoint::Public(Source::Satcat | Source::Gp)
            | Endpoint::Discos(discos::Group::Objects) => {
                self.ingest |= matches!(endpoint, Endpoint::Track(Feed::Gp));
                self.classify = true;
                self.master = true;
            }
            Endpoint::Public(Source::Manifest) | Endpoint::KeepTrack(Group::Catalogue) => {
                self.classify = true
            }
            _ => {}
        }
    }
}
impl<'a> Config<'a> {
    pub(super) fn parse(
        args: &[String],
        settings: &'a Settings,
    ) -> Result<(Option<Self>, Vec<String>)> {
        let (mut enabled, mut rebuild) = (false, false);
        let mut rest = Vec::new();
        for arg in args {
            match arg.as_str() {
                "--pipeline" if !enabled => enabled = true,
                "--rebuild-master" if !rebuild => rebuild = true,
                "--pipeline" | "--rebuild-master" => return Err("duplicate pipeline option".into()),
                _ => rest.push(arg.clone()),
            }
        }
        if rebuild && !enabled {
            return Err("--rebuild-master requires --pipeline".into());
        }
        Ok((enabled.then_some(Self { settings, rebuild }), rest))
    }
    fn apply(&self, job: fn(&mut Connection) -> Result<Value>) -> Result<Value> {
        let mut db = Connection::open_with_flags(
            self.settings.database(),
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA cache_size=-4096;")?;
        job(&mut db)
    }
    pub(super) fn finish(&self, cycle: &mut Cycle, live: bool) {
        self.process(cycle, live, |job| match job {
            Job::Ingest => space_track::ingest::snapshot(self.settings),
            Job::Classify => self.apply(|db| classify::classify(db, true)),
            Job::Master => self.apply(master::scheduled),
        })
    }
    fn process(&self, cycle: &mut Cycle, live: bool, mut run: impl FnMut(Job) -> Result<Value>) {
        let mut tasks = Tasks::default();
        for p in &cycle.plans {
            if p.status == "due"
                && (!live
                    || cycle
                        .rows
                        .iter()
                        .any(|r| r["id"] == p.endpoint.id() && r["result"]["status"] == "ok"))
            {
                tasks.include(p.endpoint);
            }
        }
        let mut stages = json!({});
        let mut blocked = false;
        for (job, name, needed) in [
            (Job::Ingest, "ingest_tle", tasks.ingest),
            (Job::Classify, "classify", tasks.classify),
            (Job::Master, "master", tasks.master),
        ] {
            let state = if job == Job::Master && !self.rebuild {
                "opt_in_required"
            } else if !needed {
                "skipped"
            } else if !live {
                "if_updated"
            } else if job == Job::Master && blocked {
                "blocked"
            } else if run(job).is_ok() {
                "ok"
            } else {
                blocked = true;
                cycle.failed = true;
                "failed"
            };
            stages[name] = json!(state);
        }
        cycle.stages = Some(stages);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Authorization, Lane};
    use space_track::Feed;

    #[test]
    fn dependencies_and_isolated_writes() -> Result<()> {
        let settings = Settings::load()?;
        let cfg = Config {
            settings: &settings,
            rebuild: true,
        };
        let mut db = Connection::open_in_memory()?;
        let auth = Authorization {
            pipeline: Some(cfg),
            discos: Some("stub"),
            ..Default::default()
        };
        let mut c = Cycle::read(&mut db, auth, Lane::Remaining)?;
        assert!(c.rows.iter().any(|r| r["id"] == "public-spacebook-omm"));
        c.execute(|e| {
            Ok(json!({"status":match e{
                Endpoint::Public(Source::BookCat|Source::BookOmm|Source::Socrates)=>"ok",
                Endpoint::Discos(_)=>"partial",
                _=>"unchanged"
            }}))
        });
        cfg.process(&mut c, true, |_| panic!("unexpected rebuild"));
        assert!(!c.failed);
        db.execute_batch(include_str!("../public.sql"))?;
        db.execute_batch("INSERT INTO ct_satcat(norad,name,kind,perigee,apogee,center,orbit_type) VALUES(1,'A','PAY',500,520,'EA','ORB')")?;
        c.execute(|e|Ok(json!({"status":if matches!(e,Endpoint::Public(Source::Satcat|Source::Gp)){"ok"}else{"unchanged"}})));
        let mut jobs = vec![];
        cfg.process(&mut c, true, |job| {
            jobs.push(job);
            match job {
                Job::Classify => classify::classify(&mut db, true),
                Job::Master => master::scheduled(&mut db),
                _ => panic!(),
            }
        });
        assert_eq!(jobs, [Job::Classify, Job::Master]);
        assert!(!c.failed, "{:?}", c.stages);
        assert_eq!(
            db.query_row("SELECT count(*) FROM object_classification", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        Ok(())
    }

    #[test]
    fn ingest_failure_blocks_master_and_redacts() -> Result<()> {
        let settings = Settings::load()?;
        let cfg = Config {
            settings: &settings,
            rebuild: true,
        };
        let mut db = Connection::open_in_memory()?;
        let mut c = Cycle::read(&mut db, Authorization::default(), Lane::All)?;
        let plan = Endpoint::Track(Feed::Gp).plan(&db, crate::store::now_ms()?)?;
        c.rows.push(plan.row(&db)?);
        c.plans.push(plan);
        c.execute(|_| Ok(json!({"status":"ok"})));
        cfg.process(&mut c, true, |job| match job {
            Job::Ingest => Err("sensitive".into()),
            Job::Classify => Ok(json!({})),
            Job::Master => panic!(),
        });
        assert!(c.failed);
        assert_eq!(
            c.report(true)["pipeline"],
            json!({"ingest_tle":"failed","classify":"ok","master":"blocked"})
        );
        assert!(!c.report(true).to_string().contains("sensitive"));
        Ok(())
    }
}
