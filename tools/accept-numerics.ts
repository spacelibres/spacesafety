import assert from "node:assert/strict";
import { screen } from "../src/lib/core/screening";
import type { TrajectorySampleMsg } from "../src/lib/grpc/proto";
import { EPOCH } from "./lib/acceptance";

// Frozen local regression limits. These short arcs test the screening kernel,
// not the accuracy of an external orbit determination or propagation service.
const tolerance = { seconds: 0.01, metres: 1, absolutePc: 1e-6, relativePc: 0.001 };
interface Case {
  name: string;
  radius: number;
  velocity: number;
  relative: number;
  miss: number;
  phase?: number;
  covariance?: "absent" | "singular";
  disjoint?: boolean;
}
const leo = { radius: 6900, velocity: 7.6, relative: 1, miss: 0.05 };
const cases: Case[] = [
  { ...leo, name: "LEO" },
  { ...leo, name: "HEO perigee", radius: 7300, velocity: 9.8, relative: 0.5 },
  { ...leo, name: "GEO low speed", radius: 42164, velocity: 3.0746, relative: 0.01 },
  { ...leo, name: "opposing velocities", relative: -15.2, phase: 0.5 },
  { ...leo, name: "off-grid TCA", phase: 0.375 },
  { ...leo, name: "central encounter", miss: 0 },
  { ...leo, name: "low probability", miss: 0.6 },
  { ...leo, name: "missing covariance", covariance: "absent" },
  { ...leo, name: "degenerate covariance", covariance: "singular" },
  { ...leo, name: "disjoint", disjoint: true },
];

// For isotropic Gaussian position error the squared, scaled distance is
// noncentral chi-square (2 degrees of freedom). Evaluate the Poisson mixture
// using positive gamma tails, independent of the kernel's polar quadrature.
function referencePc(miss: number, sigma: number, radius: number) {
  const lambda = miss ** 2 / (2 * sigma ** 2);
  const x = radius ** 2 / (2 * sigma ** 2);
  let weight = Math.exp(-lambda), first = Math.exp(-x) * x, probability = 0;
  for (let k = 0; k < 100; k++) {
    let gamma = first, term = first;
    for (let j = k + 2; j < k + 30; j++) {
      term *= x / j;
      gamma += term;
    }
    probability += weight * gamma;
    first *= x / (k + 2);
    weight *= lambda / (k + 1);
  }
  return probability;
}

function track(c: Case, peer: boolean): TrajectorySampleMsg {
  const id = c.name + (peer ? "-b" : "-a");
  const covariance = new Array<number>(36).fill(0);
  if (c.covariance !== "singular") {
    for (const i of [0, 7, 14]) covariance[i] = 0.005;
  }
  const vy = c.velocity + (peer ? c.relative : 0);
  return {
    trajectoryId: id, objectId: id, objectName: id, hardBodyRadiusKm: 0.005, stateSource: "operator_ephemeris",
    states: Array.from({ length: 121 }, (_, i) => {
      const t = i - 60 - (c.phase ?? 0);
      return {
        epochMs: String(EPOCH + 1000 * (t + (peer && c.disjoint ? 300 : 0))),
        px: c.radius + (peer ? c.miss : 0), py: vy*t, pz: 0, vx: 0, vy, vz: 0,
        covariance: peer && c.covariance === "absent" ? [] : covariance,
      };
    }),
  };
}

class NumericalReplay {
  run() {
    let failures = 0;
    console.log(JSON.stringify({ tolerance, epoch: new Date(EPOCH), frame: "EME2000", distance: "km" }));
    for (const c of cases) {
      for (const reverse of [false, true]) {
        const jobId = c.name + (reverse ? " reverse" : "");
        try {
          const { approaches } = screen({ jobId, primary: track(c, reverse), secondary: track(c, !reverse), maxSamplePoints: 4000 });
          assert.equal(approaches.length, c.disjoint ? 0 : 1, jobId + " encounter count");
          if (c.disjoint) { console.log(jobId, "empty overlap"); continue; }
          const hit = approaches[0];
          const seconds = Math.abs(Number(hit.tcaEpochMs) - EPOCH) / 1000;
          const metres = Math.abs(hit.totalMissDistanceKm - c.miss) * 1000;
          const expected = c.covariance ? null : referencePc(c.miss, 0.1, 0.01);
          const actual = hit.probabilityOfCollision ?? null;
          const absolutePc = expected === null || actual === null ? null : Math.abs(actual - expected);
          const relativePc = absolutePc !== null && expected ? absolutePc / expected : null;
          console.log(JSON.stringify({ jobId, seconds, metres, expected, actual, absolutePc, relativePc }));
          assert.ok(seconds <= tolerance.seconds && metres <= tolerance.metres);
          if (expected === null) {
            assert.equal(actual, null);
            assert.ok(hit.pcFailureReason);
          } else {
            assert.ok(absolutePc !== null && absolutePc <= tolerance.absolutePc);
            assert.ok(relativePc !== null && relativePc <= tolerance.relativePc);
            assert.equal(hit.lowRelativeSpeed, Math.abs(c.relative) < 0.1);
          }
        } catch (error) {
          failures++;
          console.error(jobId, (error as Error).message);
        }
      }
    }
    assert.equal(failures, 0, "benchmark failures");
  }
}

new NumericalReplay().run();
