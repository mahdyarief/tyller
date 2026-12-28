import { stateText } from "@/features/agents/monitor/activity";
import { expect, it } from "vitest";
import type { TaskItem } from "../WorkerPanel";
import { quietWorker, workerStatus } from "../workerStatus";

it("keeps a question until its task is closed, as Tasks does", () => {
	const task = (status: TaskItem["status"], runs = ["a"]): TaskItem[] => [
		{ id: 1, title: "t", revision: 1, status, runs },
	];
	const run = { runId: "a", status: "question" };
	expect(workerStatus(run)).toBe("question");
	expect(workerStatus(run, task("needs_you"))).toBe("question");
	expect(workerStatus(run, task("done", ["b"]))).toBe("question");
	expect(workerStatus(run, task("done"))).toBe("reported");
	expect(workerStatus(run, task("canceled"))).toBe("reported");
	expect(workerStatus({ runId: "a", status: "running" }, task("done"))).toBe(
		"running",
	);
});

it("calls a finished worker that waits for its next task free", () => {
	const run = { runId: "a", status: "complete", free: true };
	expect(stateText(workerStatus(run))).toBe("Free");
	expect(stateText(workerStatus({ ...run, free: undefined }))).toBe("Done");
});

it("never infers terminal silence from report age or overrides a prompt", () => {
	const run = {
		runId: "a", tabName: "Worker", status: "running", revision: 1,
		canTakeover: false, updatedAt: Date.now() - 600_000,
	};
	expect(quietWorker(run)).toBe(false);
	const quiet = { ...run, quietSince: Date.now() - 120_000 };
	expect(quietWorker(quiet)).toBe(true);
	expect(quietWorker({ ...quiet, wait: { reason: "clear", source: "readiness", observedAt: 1 } })).toBe(true);
	expect(quietWorker({ ...quiet, wait: {
		reason: "trust", source: "prompt", observedAt: Date.now(),
	} })).toBe(false);
	for (const status of ["ended", "reported", "complete", "failed", "question"])
		expect(quietWorker({ ...quiet, status })).toBe(false);
});
