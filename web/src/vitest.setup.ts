import { configure } from "@solidjs/testing-library";

// Tests wait for lazily imported chunks. On a busy machine that took 7 s
// and once over 10 s, so the default of 1 s failed at random. Absence is never awaited.
configure({ asyncUtilTimeout: 20_000 });
