// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { MessageButton, messageLayout } from "./Composer";
import { AgentPicker } from "./AgentPicker";
import { pendingReply } from "../tests/fixtures/coordinator";

afterEach(cleanup);

it("moves controls below wrapped or narrow input and caps growth at eight lines", () => {
  expect(messageLayout(320, 16, 16)).toEqual({ footer: false, height: 16 });
  expect(messageLayout(320, 32, 16)).toEqual({ footer: true, height: 32 });
  expect(messageLayout(120, 16, 16)).toEqual({ footer: true, height: 16 });
  expect(messageLayout(320, 512, 16)).toEqual({ footer: true, height: 128 });
});

it.each(["Send", "Stop reply", "Queue message", "Retry message"])("names the %s icon", (label) => {
  render(() => <MessageButton label={label} stop={label === "Stop reply"} disabled={false} run={vi.fn()} />);
  const button = screen.getByRole("button", { name: label });
  expect(button.title).toBe(label);
  expect(button.querySelector("svg")).toBeTruthy();
});

it("moves picker focus with arrows and typeahead without committing the draft", async () => {
  const select = vi.fn();
  render(() => <AgentPicker agents={pendingReply.access.agents}
    active={pendingReply.access.active} next={null} busy={false} disabled={false}
    select={select} discover={async engine => ({
      kind: "models", engine, remembered: null, reason: null, models: [],
    })} />);
  fireEvent.click(screen.getByRole("button", { name: "Codex · CLI default" }));
  const codex = await screen.findByLabelText("Agent Codex");
  const claude = screen.getByLabelText("Agent Claude Code");
  fireEvent.keyDown(codex, { key: "ArrowDown" });
  expect(document.activeElement).toBe(claude);
  fireEvent.keyDown(claude, { key: "c" });
  expect(document.activeElement).toBe(codex);
  expect(codex.getAttribute("aria-pressed")).toBe("true");
  expect(select).not.toHaveBeenCalled();
});

it.each(["disabled", "agentDisabled", "launcherUnavailable", null] as const)("Freebuff has no model catalog and routes %s", async reason => {
  const select = vi.fn();
  const discover = vi.fn();
  const cli = vi.fn();
  const tools = vi.fn();
  render(() => <AgentPicker agents={[...pendingReply.access.agents,
    {id:"freebuff", label:"Freebuff", available: !reason, reason, models:[]}]}
    active={pendingReply.access.active} next={null} busy={false} disabled={false}
    select={select} discover={discover} cliSettings={cli} enableTools={tools} />);
  fireEvent.click(screen.getByRole("button", {name:"Codex · CLI default"}));
  fireEvent.click(await screen.findByLabelText(/^Agent Freebuff/));
  expect(discover).not.toHaveBeenCalledWith("freebuff");
  if (reason) {
    expect(reason === "disabled" ? tools : cli).toHaveBeenCalledOnce();
    expect(select).not.toHaveBeenCalled();
  } else {
    await screen.findByText("Use Freebuff");
    expect(screen.queryByText("Model")).toBeNull();
    fireEvent.click(await screen.findByText("Use Freebuff"));
    expect(select).toHaveBeenCalledWith({agentId:"freebuff", modelId:null});
  }
});
