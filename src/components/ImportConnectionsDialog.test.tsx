// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ConnectionProfile, ImportCandidate, ImportPreview } from "../api";

const saved: ConnectionProfile[] = [];
let failOn = -1;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args: { profile?: ConnectionProfile }) => {
    if (cmd === "save_profile" && args.profile) {
      if (saved.length === failOn) throw "no se pudo guardar";
      saved.push(args.profile);
    }
  }),
}));

import ImportConnectionsDialog from "./ImportConnectionsDialog";

const profile = (name: string, over: Partial<ConnectionProfile> = {}): ConnectionProfile => ({
  id: "",
  name,
  host: "db.example.test",
  port: 5432,
  database: "shop",
  user: "ana",
  password: "",
  sslMode: "disable",
  readOnly: true,
  production: false,
  caCertPath: null,
  hasPassword: false,
  ssh: { enabled: false, host: "", port: 22, user: "", keyPath: null, useAgent: false, agentIdentity: null, fingerprint: null, secret: "", hasSecret: false, clearSecret: false, jumps: [] },
  engine: "postgres",
  mongo: { extraHosts: "", authSource: null, replicaSet: null, directConnection: false },
  sqlite: { path: "" },
  redis: { db: 0 },
  ...over,
});

const candidate = (name: string, over: Partial<ImportCandidate> = {}): ImportCandidate => ({
  profile: profile(name),
  group: null,
  notes: [],
  duplicate: false,
  ...over,
});

const preview = (candidates: ImportCandidate[], skipped = 0): ImportPreview => ({ source: "dbeaver", candidates, skipped });

beforeEach(() => {
  saved.length = 0;
  failOn = -1;
});
afterEach(cleanup);

describe("ImportConnectionsDialog", () => {
  it("saves the marked connections with fresh ids and no password, leaving duplicates out by default", async () => {
    const user = userEvent.setup();
    const onDone = vi.fn();
    render(
      <ImportConnectionsDialog
        preview={preview([candidate("Staging", { notes: ["no_user"] }), candidate("Local", { duplicate: true }), candidate("Docs")], 2)}
        onDone={onDone}
        onClose={() => {}}
      />,
    );
    expect(screen.getByText(/Falta el usuario/)).toBeTruthy();
    expect(screen.getByText(/2 conexiones de otros motores/)).toBeTruthy();
    expect(screen.getByText("ya existe")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Importar 2" }));
    await waitFor(() => expect(onDone).toHaveBeenCalledWith(2));
    expect(saved.map((p) => p.name)).toEqual(["Staging", "Docs"]);
    expect(new Set(saved.map((p) => p.id)).size).toBe(2);
    expect(saved.every((p) => p.id && p.password === "" && p.readOnly)).toBe(true);
  });

  it("lets the user include a duplicate and untick the rest", async () => {
    const user = userEvent.setup();
    const onDone = vi.fn();
    render(
      <ImportConnectionsDialog
        preview={preview([candidate("Staging"), candidate("Local", { duplicate: true })])}
        onDone={onDone}
        onClose={() => {}}
      />,
    );
    await user.click(screen.getByRole("checkbox", { name: /Staging/ }));
    await user.click(screen.getByRole("checkbox", { name: /Local/ }));
    await user.click(screen.getByRole("button", { name: "Importar 1" }));
    await waitFor(() => expect(onDone).toHaveBeenCalledWith(1));
    expect(saved.map((p) => p.name)).toEqual(["Local"]);
  });

  it("does not import anything when nothing is ticked", async () => {
    const user = userEvent.setup();
    render(<ImportConnectionsDialog preview={preview([candidate("Staging")])} onDone={() => {}} onClose={() => {}} />);
    await user.click(screen.getByRole("checkbox", { name: /Staging/ }));
    expect((screen.getByRole("button", { name: "Importar 0" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("after a failure unticks what was already saved so a retry does not duplicate it", async () => {
    const user = userEvent.setup();
    const onDone = vi.fn();
    failOn = 1;
    render(
      <ImportConnectionsDialog preview={preview([candidate("Uno"), candidate("Dos"), candidate("Tres")])} onDone={onDone} onClose={() => {}} />,
    );
    await user.click(screen.getByRole("button", { name: "Importar 3" }));
    await screen.findByText(/no se pudo guardar/);
    expect(onDone).not.toHaveBeenCalled();
    expect(saved.map((p) => p.name)).toEqual(["Uno"]);
    expect((screen.getByRole("checkbox", { name: /Uno/ }) as HTMLInputElement).checked).toBe(false);
    expect(screen.getByRole("button", { name: "Importar 2" })).toBeTruthy();
  });

  it("explains an empty file", () => {
    render(<ImportConnectionsDialog preview={preview([])} onDone={() => {}} onClose={() => {}} />);
    expect(screen.getByText(/No hay conexiones de PostgreSQL ni de MongoDB/)).toBeTruthy();
    expect(screen.queryByRole("checkbox")).toBeNull();
  });
});
