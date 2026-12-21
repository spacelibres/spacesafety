import assert from "node:assert/strict";
import Database from "better-sqlite3";
import { claim,initPublic,replaceCatalogue } from "../src/lib/sources/public-catalogue";

const db = new Database(":memory:");
initPublic(db);
const now = Date.now();
assert.ok(claim(db,"gp",now));
assert.equal(claim(db,"gp",now+7199999),false);
assert.ok(claim(db,"gp",now+7200000));
const header = "OBJECT_NAME,OBJECT_ID,EPOCH,MEAN_MOTION,ECCENTRICITY,INCLINATION,RA_OF_ASC_NODE,ARG_OF_PERICENTER,MEAN_ANOMALY,EPHEMERIS_TYPE,CLASSIFICATION_TYPE,NORAD_CAT_ID,ELEMENT_SET_NO,REV_AT_EPOCH,BSTAR,MEAN_MOTION_DOT,MEAN_MOTION_DDOT";
const record = 'CALSPHERE 1,1964-063C,2026-12-21T02:30:36.745344,13.76801413,.0027837,90.2242,76.1280,89.6357,341.7122,0,U,900,999,9714,.30174E-3,.307E-5,0';
const csv = header+"\r\n"+record+"\r\n";
assert.equal(replaceCatalogue(db,"gp",csv),1);
for (const bad of [csv.trim(),csv+record+"\n",csv.replace("2026-","2025-"),csv.replace(".0027837","2.0"),csv.replace("EPOCH","TIME")]) {
  assert.throws(()=>replaceCatalogue(db,"gp",bad));
  assert.equal(db.prepare("SELECT epoch FROM ct_gp WHERE norad=900").pluck().get(),"2026-12-21T02:30:36.745344Z");
}
const satcat = "OBJECT_NAME,OBJECT_ID,NORAD_CAT_ID,OBJECT_TYPE,OPS_STATUS_CODE,OWNER,LAUNCH_DATE,LAUNCH_SITE,DECAY_DATE,PERIOD,INCLINATION,APOGEE,PERIGEE,RCS,DATA_STATUS_CODE,ORBIT_CENTER,ORBIT_TYPE\n"+
  'CALSPHERE 1,1964-063C,900,PAY,+,US,1964-10-06,AFWTR,,104.59,90.22,996,955,0.0510,,EA,ORB\n'+
  'SPUTNIK 1,1957-001B,2,PAY,D,CIS,1957-10-04,TYMSC,1958-01-03,96.10,65.00,938,214,,,EA,IMP\n';
assert.equal(replaceCatalogue(db,"satcat",satcat),2);
assert.equal(db.prepare("SELECT decay FROM ct_satcat WHERE norad=2").pluck().get(),"1958-01-03");
assert.equal(db.prepare("SELECT count(*) FROM public_index").pluck().get(),2);
assert.throws(()=>replaceCatalogue(db,"satcat",satcat.split("\n").slice(0,2).join("\n")+"\n"));
assert.equal(db.prepare("SELECT count(*) FROM ct_satcat").pluck().get(),2);
db.close();
console.log("Catalogue merge, history, GP validation, rollback and refresh limits passed.");
