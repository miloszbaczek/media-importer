import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

interface Author {
  id: number;
  name: string;
  created_at: string;
}

interface Device {
  id: number;
  label: string;
  make: string;
  model: string;
  serial_number: string | null;
  author_id: number;
  author_name: string | null;
}

interface AppSettings {
  dest_root: string;
  folder_template: string;
  filename_template: string;
  unknown_date_folder: string;
  write_missing_author: boolean;
  date_fallback_mtime: boolean;
  move_local_files: boolean;
  exiftool_path: string | null;
}

interface MtpDeviceInfo {
  id: string;
  name: string;
  manufacturer: string;
}

interface ImportPlanItem {
  source_display: string;
  target_path: string;
  is_duplicate: boolean;
  detected_make: string | null;
  detected_model: string | null;
  detected_serial: string | null;
  resolved_author: string | null;
  will_write_author: boolean;
  timestamp_display: string | null;
}

interface ImportPlanSummary {
  total_scanned: number;
  to_import: number;
  duplicates: number;
  missing_author_count: number;
  unknown_date_count: number;
  exiftool_available: boolean;
  items: ImportPlanItem[];
}

interface ImportExecutionReport {
  imported: number;
  skipped_duplicates: number;
  authors_written: number;
  errors: string[];
}

interface ProgressEvent {
  phase: "scanning" | "importing";
  current: number;
  total: number;
  current_file: string;
}

let currentPlan: ImportPlanSummary | null = null;
let cachedAuthors: Author[] = [];
const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

// Tabs
document.querySelectorAll<HTMLButtonElement>(".tab").forEach((btn) => {
  btn.addEventListener("click", () => {
    document.querySelectorAll(".tab").forEach((b) => b.classList.remove("active"));
    document.querySelectorAll(".tab-panel").forEach((p) => p.classList.remove("active"));
    btn.classList.add("active");
    $(`tab-${btn.dataset.tab}`).classList.add("active");
  });
});

// Source kind switching
$<HTMLSelectElement>("source-kind").addEventListener("change", () => {
  const kind = $<HTMLSelectElement>("source-kind").value;
  $("source-path-group").classList.toggle("hidden", kind === "MtpDevice");
  $("source-mtp-group").classList.toggle("hidden", kind !== "MtpDevice");
});

// Preset folder templates
document.querySelectorAll<HTMLButtonElement>(".preset-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    $<HTMLInputElement>("folder-template").value = btn.dataset.tpl || "{YYYY}/{MM}/{DD}";
  });
});

async function refreshEnvironment() {
  const env = await invoke<{
    exiftool_path: string | null;
    drives: string[];
    mtp_devices: MtpDeviceInfo[];
  }>("get_environment_status");

  const badge = $("exiftool-badge");
  if (env.exiftool_path) {
    badge.textContent = `ExifTool: aktywny`;
    badge.className = "badge badge-ok";
    badge.title = env.exiftool_path;
  } else {
    badge.textContent = "ExifTool: nie wykryto (tylko szybki odczyt Rust)";
    badge.className = "badge badge-warn";
  }

  const drivesRow = $("quick-drives");
  drivesRow.innerHTML = "";
  for (const d of env.drives) {
    const chip = document.createElement("button");
    chip.className = "chip";
    chip.textContent = d;
    chip.addEventListener("click", () => {
      $<HTMLInputElement>("source-path").value = d;
    });
    drivesRow.appendChild(chip);
  }

  renderMtpSelect(env.mtp_devices);
}

function renderMtpSelect(list: MtpDeviceInfo[]) {
  const sel = $<HTMLSelectElement>("mtp-select");
  sel.innerHTML = "";
  if (list.length === 0) {
    const opt = document.createElement("option");
    opt.value = "";
    opt.textContent = "Brak wykrytych urządzeń MTP";
    sel.appendChild(opt);
    return;
  }
  for (const d of list) {
    const opt = document.createElement("option");
    opt.value = d.id;
    opt.textContent = `${d.name}${d.manufacturer ? ` (${d.manufacturer})` : ""}`;
    sel.appendChild(opt);
  }
}

async function loadSettingsIntoUi() {
  const s = await invoke<AppSettings>("get_settings");
  $<HTMLInputElement>("dest-root").value = s.dest_root;
  $<HTMLInputElement>("folder-template").value = s.folder_template || "{YYYY}/{MM}/{DD}";
  $<HTMLInputElement>("filename-template").value = s.filename_template || "";
  $<HTMLInputElement>("unknown-date-folder").value = s.unknown_date_folder || "_Nieznana_Data";
  $<HTMLInputElement>("opt-write-author").checked = s.write_missing_author;
  $<HTMLInputElement>("opt-fallback-mtime").checked = s.date_fallback_mtime;
  $<HTMLInputElement>("opt-move-local").checked = s.move_local_files;
  $<HTMLInputElement>("exiftool-path").value = s.exiftool_path || "";
}

async function saveSettingsFromUi() {
  const settings: AppSettings = {
    dest_root: $<HTMLInputElement>("dest-root").value.trim(),
    folder_template: $<HTMLInputElement>("folder-template").value.trim() || "{YYYY}/{MM}/{DD}",
    filename_template: $<HTMLInputElement>("filename-template").value.trim(),
    unknown_date_folder: $<HTMLInputElement>("unknown-date-folder").value.trim() || "_Nieznana_Data",
    write_missing_author: $<HTMLInputElement>("opt-write-author").checked,
    date_fallback_mtime: $<HTMLInputElement>("opt-fallback-mtime").checked,
    move_local_files: $<HTMLInputElement>("opt-move-local").checked,
    exiftool_path: $<HTMLInputElement>("exiftool-path").value.trim() || null,
  };
  await invoke("save_settings", { settings });
}

async function refreshAuthorsAndDevices() {
  const authors = await invoke<Author[]>("list_authors");
  cachedAuthors = authors;
  const devices = await invoke<Device[]>("list_devices");

  const authorsList = $("authors-list");
  authorsList.innerHTML = "";
  const manualSel = $<HTMLSelectElement>("manual-author");
  const devAuthorSel = $<HTMLSelectElement>("dev-author");

  manualSel.innerHTML = '<option value="">— Brak (tylko z EXIF lub bazy urządzeń) —</option>';
  devAuthorSel.innerHTML = "";

  for (const a of authors) {
    const li = document.createElement("li");
    li.innerHTML = `<span>${escapeHtml(a.name)}</span>`;
    const delBtn = document.createElement("button");
    delBtn.className = "btn-danger";
    delBtn.textContent = "Usuń";
    delBtn.onclick = async () => {
      await invoke("delete_author", { id: a.id });
      await refreshAuthorsAndDevices();
    };
    li.appendChild(delBtn);
    authorsList.appendChild(li);

    const o1 = document.createElement("option");
    o1.value = a.name;
    o1.textContent = a.name;
    manualSel.appendChild(o1);

    const o2 = document.createElement("option");
    o2.value = String(a.id);
    o2.textContent = a.name;
    devAuthorSel.appendChild(o2);
  }

  const devicesList = $("devices-list");
  devicesList.innerHTML = "";
  for (const d of devices) {
    const li = document.createElement("li");
    const sn = d.serial_number ? ` • SN: ${escapeHtml(d.serial_number)}` : "";
    li.innerHTML = `<div><strong>${escapeHtml(d.label)}</strong><br><small>${escapeHtml(d.make)} ${escapeHtml(d.model)}${sn} → ${escapeHtml(d.author_name || "")}</small></div>`;
    const delBtn = document.createElement("button");
    delBtn.className = "btn-danger";
    delBtn.textContent = "Usuń";
    delBtn.onclick = async () => {
      await invoke("delete_device", { id: d.id });
      await refreshAuthorsAndDevices();
    };
    li.appendChild(delBtn);
    devicesList.appendChild(li);
  }
}

$("btn-browse-source").addEventListener("click", async () => {
  const kind = $<HTMLSelectElement>("source-kind").value;
  const selected = await open({
    directory: kind !== "TakeoutZip",
    multiple: false,
    filters: kind === "TakeoutZip" ? [{ name: "ZIP", extensions: ["zip"] }] : undefined,
  });
  if (typeof selected === "string") {
    $<HTMLInputElement>("source-path").value = selected;
  }
});

$("btn-browse-dest").addEventListener("click", async () => {
  const selected = await open({ directory: true, multiple: false });
  if (typeof selected === "string") {
    $<HTMLInputElement>("dest-root").value = selected;
  }
});

$("btn-refresh-mtp").addEventListener("click", async () => {
  const list = await invoke<MtpDeviceInfo[]>("list_mtp");
  renderMtpSelect(list);
});

$("btn-add-author").addEventListener("click", async () => {
  const input = $<HTMLInputElement>("new-author-name");
  if (!input.value.trim()) return;
  await invoke("create_author", { name: input.value.trim() });
  input.value = "";
  await refreshAuthorsAndDevices();
});

$("btn-add-device").addEventListener("click", async () => {
  const make = $<HTMLInputElement>("dev-make").value.trim();
  const model = $<HTMLInputElement>("dev-model").value.trim();
  const rawLabel = $<HTMLInputElement>("dev-label").value.trim();
  const label = rawLabel || [make, model].filter(Boolean).join(" ");
  const serial = $<HTMLInputElement>("dev-serial").value.trim() || null;
  const authorId = Number($<HTMLSelectElement>("dev-author").value);

  if (!authorId) {
    alert("Najpierw dodaj i wybierz autora.");
    return;
  }
  if (!label) {
    alert("Podaj nazwę urządzenia lub producenta/model.");
    return;
  }

  try {
    await invoke("upsert_device", {
      id: null,
      label,
      make,
      model,
      serialNumber: serial,
      authorId,
    });
    $<HTMLInputElement>("dev-label").value = "";
    $<HTMLInputElement>("dev-make").value = "";
    $<HTMLInputElement>("dev-model").value = "";
    $<HTMLInputElement>("dev-serial").value = "";
    await refreshAuthorsAndDevices();
  } catch (err) {
    alert(`Błąd zapisu urządzenia: ${err}`);
  }
});

$("btn-save-settings").addEventListener("click", async () => {
  await saveSettingsFromUi();
  await refreshEnvironment();
  alert("Ustawienia zapisane.");
});

$("btn-clear-history").addEventListener("click", async () => {
  const removed = await invoke<number>("clear_import_history");
  alert(`Wyczyszczono historię importu (usunięto wpisów: ${removed}).`);
});

function showProgress(phaseLabel: string, current: number, total: number, currentFile: string) {
  $("progress-box").classList.remove("hidden");
  $("progress-phase").textContent = phaseLabel;
  const pct = total > 0 ? Math.min(100, Math.round((current / total) * 100)) : 0;
  $("progress-counter").textContent = total > 0 ? `${current} / ${total} (${pct}%)` : "Przygotowanie...";
  $<HTMLDivElement>("progress-fill").style.width = `${pct}%`;
  $("progress-file").textContent = currentFile;
}

function hideProgress() {
  $("progress-box").classList.add("hidden");
}

listen<ProgressEvent>("import-progress", (event) => {
  const { phase, current, total, current_file } = event.payload;
  const label =
    phase === "scanning"
      ? "Skanowanie i odczyt metadanych EXIF..."
      : "Kopiowanie plików i zapis metadanych (NAS / dysk)...";
  showProgress(label, current, total, current_file);
});

async function runDryRunPlan() {
  try {
    await saveSettingsFromUi();
    const kind = $<HTMLSelectElement>("source-kind").value;
    const source =
      kind === "MtpDevice"
        ? { kind: "MtpDevice", device_id: $<HTMLSelectElement>("mtp-select").value }
        : kind === "TakeoutZip"
          ? { kind: "TakeoutZip", path: $<HTMLInputElement>("source-path").value.trim() }
          : { kind: "LocalFolder", path: $<HTMLInputElement>("source-path").value.trim() };

    const manualAuthor = $<HTMLSelectElement>("manual-author").value || null;
    $("btn-plan").textContent = "Skanowanie...";
    showProgress("Przygotowanie skanowania źródła...", 0, 0, "");
    const plan = await invoke<ImportPlanSummary>("plan_import", {
      source,
      manualAuthorOverride: manualAuthor,
    });
    currentPlan = plan;
    renderPlan(plan);
  } catch (err) {
    alert(`Błąd planowania: ${err}`);
  } finally {
    hideProgress();
    $("btn-plan").textContent = "Skanuj i pokaż podgląd (Dry Run)";
  }
}

$("btn-plan").addEventListener("click", runDryRunPlan);

$("btn-execute").addEventListener("click", async () => {
  if (!currentPlan) return;
  try {
    $<HTMLButtonElement>("btn-execute").disabled = true;
    $<HTMLButtonElement>("btn-execute").textContent = "Importowanie...";
    showProgress("Rozpoczynanie importu...", 0, currentPlan.to_import, "");
    const report = await invoke<ImportExecutionReport>("run_import", { plan: currentPlan });
    const log = $("import-log");
    log.classList.remove("hidden");
    log.innerHTML = `
      <h2>Raport importu</h2>
      <p>Zaimportowano: <strong>${report.imported}</strong> • Pominięto duplikatów: <strong>${report.skipped_duplicates}</strong> • Zapisano autorów w EXIF: <strong>${report.authors_written}</strong></p>
      ${report.errors.length ? `<pre>${escapeHtml(report.errors.join("\n"))}</pre>` : ""}
    `;
  } catch (err) {
    alert(`Błąd importu: ${err}`);
  } finally {
    hideProgress();
    $<HTMLButtonElement>("btn-execute").textContent = "Rozpocznij import";
  }
});

function renderDetectedDevices(plan: ImportPlanSummary) {
  const box = $("detected-devices-box");
  const list = $("detected-devices-list");
  list.innerHTML = "";

  const groups = new Map<
    string,
    {
      make: string;
      model: string;
      serial: string | null;
      count: number;
      assignedAuthor: string | null;
    }
  >();

  for (const item of plan.items) {
    const make = (item.detected_make || "").trim();
    const model = (item.detected_model || "").trim();
    const serial = item.detected_serial ? item.detected_serial.trim() : null;
    if (!make && !model) continue;

    const key = `${make.toLowerCase()}|${model.toLowerCase()}|${(serial || "").toLowerCase()}`;
    const existing = groups.get(key);
    if (existing) {
      existing.count += 1;
      if (!existing.assignedAuthor && item.resolved_author) {
        existing.assignedAuthor = item.resolved_author;
      }
    } else {
      groups.set(key, {
        make,
        model,
        serial,
        count: 1,
        assignedAuthor: item.resolved_author,
      });
    }
  }

  if (groups.size === 0) {
    box.classList.add("hidden");
    return;
  }

  box.classList.remove("hidden");
  for (const g of groups.values()) {
    const row = document.createElement("div");
    row.className = "detected-device-row";

    const labelText = [g.make, g.model].filter(Boolean).join(" ");
    const snText = g.serial ? ` • SN: ${escapeHtml(g.serial)}` : "";
    const statusText = g.assignedAuthor
      ? `→ <strong>${escapeHtml(g.assignedAuthor)}</strong>`
      : `<span style="color: var(--warn)">brak przypisanego autora</span>`;

    const info = document.createElement("div");
    info.className = "detected-device-info";
    info.innerHTML = `<strong>${escapeHtml(labelText)}</strong>${snText} (${g.count} plików) ${statusText}`;
    row.appendChild(info);

    if (!g.assignedAuthor) {
      const actions = document.createElement("div");
      actions.className = "detected-device-actions";

      if (cachedAuthors.length === 0) {
        const hint = document.createElement("span");
        hint.className = "hint";
        hint.textContent = "Dodaj autora w zakładce „Autorzy i urządzenia”";
        actions.appendChild(hint);
      } else {
        const sel = document.createElement("select");
        for (const a of cachedAuthors) {
          const opt = document.createElement("option");
          opt.value = String(a.id);
          opt.textContent = a.name;
          sel.appendChild(opt);
        }

        const btn = document.createElement("button");
        btn.className = "btn-primary";
        btn.textContent = "Przypisz do autora";
        btn.onclick = async () => {
          btn.disabled = true;
          btn.textContent = "Zapisywanie...";
          try {
            await invoke("upsert_device", {
              id: null,
              label: labelText,
              make: g.make,
              model: g.model,
              serialNumber: g.serial,
              authorId: Number(sel.value),
            });
            await refreshAuthorsAndDevices();
            await runDryRunPlan();
          } catch (err) {
            alert(`Błąd przypisywania urządzenia: ${err}`);
            btn.disabled = false;
            btn.textContent = "Przypisz do autora";
          }
        };

        actions.appendChild(sel);
        actions.appendChild(btn);
      }
      row.appendChild(actions);
    }

    list.appendChild(row);
  }
}

function renderPlan(plan: ImportPlanSummary) {
  $("plan-summary").classList.remove("hidden");
  $("sum-total").textContent = String(plan.total_scanned);
  $("sum-import").textContent = String(plan.to_import);
  $("sum-dups").textContent = String(plan.duplicates);
  $("sum-nodate").textContent = String(plan.unknown_date_count);
  $("sum-noauthor").textContent = String(plan.missing_author_count);

  renderDetectedDevices(plan);

  const tbody = $("plan-tbody");
  tbody.innerHTML = "";
  for (const item of plan.items.slice(0, 500)) {
    const tr = document.createElement("tr");
    const dev = [item.detected_make, item.detected_model].filter(Boolean).join(" ") || "—";
    const author = item.resolved_author
      ? `${escapeHtml(item.resolved_author)}${item.will_write_author ? " (+EXIF)" : ""}`
      : "—";
    const status = item.is_duplicate ? "Duplikat (pominięty)" : "Do importu";
    tr.innerHTML = `
      <td>${escapeHtml(item.source_display)}</td>
      <td>${escapeHtml(item.timestamp_display || "Brak")}</td>
      <td>${escapeHtml(dev)}</td>
      <td>${author}</td>
      <td>${escapeHtml(item.target_path)}</td>
      <td>${status}</td>
    `;
    tbody.appendChild(tr);
  }
  $<HTMLButtonElement>("btn-execute").disabled = plan.to_import === 0;
}

function escapeHtml(str: string): string {
  return str
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

// Init
(async () => {
  await loadSettingsIntoUi();
  await refreshAuthorsAndDevices();
  await refreshEnvironment();
})();
