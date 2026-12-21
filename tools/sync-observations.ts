import { syncObservations } from "../src/lib/sources/observations";

void syncObservations().then(results => {
  console.table(results);
  if (results.some(r => r.status === "unavailable")) process.exitCode = 1;
});
