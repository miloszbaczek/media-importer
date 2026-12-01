import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { applyStaticTranslations, getInitialLang, Lang, t, TRANSLATIONS } from "./i18n";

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

type MediaMode =
  | "AllSameRule"
  | "SeparateRules"
  | "ImagesOnly"
  | "RawOnly"
  | "VideosOnly"
  | "ImagesAndRawOnly"
  | "ImagesAndVideosOnly"
  | "RawAndVideosOnly";

interface AppSettings {
  dest_root: string;
  raw_dest_root: string;
  video_dest_root: string;
  folder_template: string;
  raw_folder_template: string;
  video_folder_template: string;
  media_mode: MediaMode;
  filename_template: string;
  unknown_date_folder: string;
  write_missing_author: boolean;
  date_fallback_mtime: boolean;
  move_local_files: boolean;
  dedup_global_history: boolean;
  exiftool_path: string | null;
  language?: string;
}

interface MtpDeviceInfo {
  id: string;
  name: string;
  manufacturer: string;
}

type ConflictResolution = "Rename" | "Overwrite" | "Skip";

interface ImportPlanItem {
  source_display: string;
  local_path: string | null;
  target_path: string;
  is_duplicate: boolean;
  has_name_conflict: boolean;
  conflict_resolution: ConflictResolution | null;
  detected_make: string | null;
  detected_model: string | null;
  detected_serial: string | null;
  resolved_author: string | null;
  ambiguous_authors: string[];
  will_write_author: boolean;
  timestamp_display: string | null;
}

interface ImportPlanSummary {
  total_scanned: number;
  to_import: number;
  duplicates: number;
  conflicts_count: number;
  image_count: number;
  raw_count: number;
  video_count: number;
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
  phase: "scanning" | "importing" | "indexing";
  current: number;
  total: number;
  current_file: string;
}

interface ArchiveIndexReport {
  scanned: number;
  newly_indexed: number;
  already_indexed: number;
  cancelled: boolean;
  errors: string[];
}

let currentPlan: ImportPlanSummary | null = null;
let planDirty = false;
let deviceAuthorOverrides: Record<string, string> = {};
let editingDeviceId: number | null = null;
let cachedAuthors: Author[] = [];
type SortKey = "source" | "date" | "device" | "author" | "target" | "status";
let sortKey: SortKey | null = null;
let sortAsc = true;
let currentLang: Lang = getInitialLang();
const tr = (key: string) => t(currentLang, key);
const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

function activateTab(tabName: string) {
  document.querySelectorAll(".tab").forEach((b) => b.classList.remove("active"));
  document.querySelectorAll(".tab-panel").forEach((p) => p.classList.remove("active"));
  const btn = document.querySelector<HTMLButtonElement>(`.tab[data-tab="${tabName}"]`);
  if (btn) btn.classList.add("active");
  $(`tab-${tabName}`).classList.add("active");
}

// Tabs
document.querySelectorAll<HTMLButtonElement>(".tab").forEach((btn) => {
  btn.addEventListener("click", () => {
    if (btn.dataset.tab) activateTab(btn.dataset.tab);
  });
});

function clearDryRunResults() {
  currentPlan = null;
  planDirty = false;
  deviceAuthorOverrides = {};
  $("plan-summary").classList.add("hidden");
  $("import-log").classList.add("hidden");
  $("media-mode-warn").classList.add("hidden");
  $<HTMLButtonElement>("btn-execute").disabled = true;
  syncMediaModeOptions(false, false, false);
  $<HTMLSelectElement>("media-mode").value = "AllSameRule";
  updateMediaSubgroupsVisibility();
}

// Source kind switching
$<HTMLSelectElement>("source-kind").addEventListener("change", () => {
  const kind = $<HTMLSelectElement>("source-kind").value;
  $("source-path-group").classList.toggle("hidden", kind === "MtpDevice");
  $("source-mtp-group").classList.toggle("hidden", kind !== "MtpDevice");
  clearDryRunResults();
});

$<HTMLInputElement>("source-path").addEventListener("input", clearDryRunResults);
$<HTMLSelectElement>("mtp-select").addEventListener("change", clearDryRunResults);

// Preset folder templates
document.querySelectorAll<HTMLButtonElement>(".preset-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    $<HTMLInputElement>("folder-template").value = btn.dataset.tpl || "{YYYY}/{MM}/{DD}";
    markPlanDirty();
  });
});

document.querySelectorAll<HTMLButtonElement>(".raw-preset-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    $<HTMLInputElement>("raw-folder-template").value = btn.dataset.tpl || "{YYYY}/{MM}/{DD}";
    markPlanDirty();
  });
});

document.querySelectorAll<HTMLButtonElement>(".video-preset-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    $<HTMLInputElement>("video-folder-template").value = btn.dataset.tpl || "{YYYY}/{MM}/{DD}";
    markPlanDirty();
  });
});

// Subtabs inside Dry Run summary
document.querySelectorAll<HTMLButtonElement>(".subtab").forEach((btn) => {
  btn.addEventListener("click", () => {
    document.querySelectorAll(".subtab").forEach((b) => b.classList.remove("active"));
    document.querySelectorAll(".subtab-panel").forEach((p) => p.classList.remove("active"));
    btn.classList.add("active");
    $(`subtab-${btn.dataset.subtab}`).classList.add("active");
  });
});

function syncMediaModeOptions(hasImages: boolean, hasRaw: boolean, hasVideos: boolean) {
  const sel = $<HTMLSelectElement>("media-mode");
  const prev = (sel.value as MediaMode) || "AllSameRule";
  const typesCount = [hasImages, hasRaw, hasVideos].filter(Boolean).length;

  const options: { value: MediaMode; label: string }[] = [];
  if (typesCount === 0) {
    options.push(
      { value: "AllSameRule", label: tr("modeAllSame") },
      { value: "SeparateRules", label: tr("modeSeparate") },
    );
  } else if (typesCount === 1) {
    const onlyLabel = hasImages
      ? tr("modeOnlyImages")
      : hasRaw
        ? tr("modeOnlyRaw")
        : tr("modeOnlyVideos");
    options.push({ value: "AllSameRule", label: onlyLabel });
  } else {
    options.push({ value: "AllSameRule", label: tr("modeDetectedAllSame") });
    options.push({ value: "SeparateRules", label: tr("modeDetectedSeparate") });
    if (hasImages) options.push({ value: "ImagesOnly", label: tr("modeImagesOnly") });
    if (hasRaw) options.push({ value: "RawOnly", label: tr("modeRawOnly") });
    if (hasVideos) options.push({ value: "VideosOnly", label: tr("modeVideosOnly") });
    if (hasImages && hasRaw && hasVideos) {
      options.push({ value: "ImagesAndRawOnly", label: tr("modeImagesAndRaw") });
      options.push({ value: "ImagesAndVideosOnly", label: tr("modeImagesAndVideos") });
      options.push({ value: "RawAndVideosOnly", label: tr("modeRawAndVideos") });
    }
  }

  sel.innerHTML = "";
  for (const o of options) {
    const opt = document.createElement("option");
    opt.value = o.value;
    opt.textContent = o.label;
    sel.appendChild(opt);
  }
  sel.value = options.some((o) => o.value === prev) ? prev : options[0].value;
}

function updateMediaSubgroupsVisibility() {
  const mode = $<HTMLSelectElement>("media-mode").value as MediaMode;
  const hasRaw = currentPlan ? currentPlan.raw_count > 0 : true;
  const hasVideos = currentPlan ? currentPlan.video_count > 0 : true;

  const showRaw = (mode === "SeparateRules" && hasRaw) || mode === "RawOnly";
  const showVideo = (mode === "SeparateRules" && hasVideos) || mode === "VideosOnly";

  $("raw-root-group").classList.toggle("hidden", !showRaw);
  $("raw-template-group").classList.toggle("hidden", mode !== "SeparateRules" || !hasRaw);
  $("video-root-group").classList.toggle("hidden", !showVideo);
  $("video-template-group").classList.toggle("hidden", mode !== "SeparateRules" || !hasVideos);
}

function markPlanDirty() {
  if (currentPlan) {
    planDirty = true;
  }
}

$<HTMLSelectElement>("media-mode").addEventListener("change", () => {
  updateMediaSubgroupsVisibility();
  markPlanDirty();
});

for (const id of [
  "dest-root",
  "raw-dest-root",
  "video-dest-root",
  "folder-template",
  "raw-folder-template",
  "video-folder-template",
]) {
  $<HTMLInputElement>(id).addEventListener("input", markPlanDirty);
}

async function refreshEnvironment() {
  const env = await invoke<{
    exiftool_path: string | null;
    drives: string[];
    mtp_devices: MtpDeviceInfo[];
  }>("get_environment_status");

  const badge = $("exiftool-badge");
  if (env.exiftool_path) {
    badge.textContent = tr("exifActive");
    badge.className = "badge badge-ok";
    badge.title = env.exiftool_path;
  } else {
    badge.textContent = tr("exifMissing");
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
      clearDryRunResults();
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
  if (s.language && s.language in TRANSLATIONS) {
    currentLang = s.language as Lang;
    $<HTMLSelectElement>("lang-select").value = currentLang;
    applyStaticTranslations(currentLang);
  }
  $<HTMLInputElement>("dest-root").value = s.dest_root;
  $<HTMLInputElement>("raw-dest-root").value = s.raw_dest_root || "";
  $<HTMLInputElement>("video-dest-root").value = s.video_dest_root || "";
  $<HTMLInputElement>("folder-template").value = s.folder_template || "{YYYY}/{MM}/{DD}";
  $<HTMLInputElement>("raw-folder-template").value = s.raw_folder_template || "{YYYY}/{MM}/{DD}";
  $<HTMLInputElement>("video-folder-template").value = s.video_folder_template || "{YYYY}/{MM}/{DD}";
  syncMediaModeOptions(false, false, false);
  $<HTMLSelectElement>("media-mode").value = "AllSameRule";
  updateMediaSubgroupsVisibility();
  $<HTMLInputElement>("filename-template").value = s.filename_template || "";
  $<HTMLInputElement>("unknown-date-folder").value = s.unknown_date_folder || "_Nieznana_Data";
  $<HTMLInputElement>("opt-write-author").checked = s.write_missing_author;
  $<HTMLInputElement>("opt-fallback-mtime").checked = s.date_fallback_mtime;
  $<HTMLInputElement>("opt-move-local").checked = s.move_local_files;
  $<HTMLInputElement>("opt-dedup-global").checked = s.dedup_global_history;
  $<HTMLInputElement>("exiftool-path").value = s.exiftool_path || "";
}

async function saveSettingsFromUi() {
  const settings: AppSettings = {
    dest_root: $<HTMLInputElement>("dest-root").value.trim(),
    raw_dest_root: $<HTMLInputElement>("raw-dest-root").value.trim(),
    video_dest_root: $<HTMLInputElement>("video-dest-root").value.trim(),
    folder_template: $<HTMLInputElement>("folder-template").value.trim() || "{YYYY}/{MM}/{DD}",
    raw_folder_template:
      $<HTMLInputElement>("raw-folder-template").value.trim() || "{YYYY}/{MM}/{DD}",
    video_folder_template:
      $<HTMLInputElement>("video-folder-template").value.trim() || "{YYYY}/{MM}/{DD}",
    media_mode: ($<HTMLSelectElement>("media-mode").value as MediaMode) || "AllSameRule",
    filename_template: $<HTMLInputElement>("filename-template").value.trim(),
    unknown_date_folder: $<HTMLInputElement>("unknown-date-folder").value.trim() || "_Nieznana_Data",
    write_missing_author: $<HTMLInputElement>("opt-write-author").checked,
    date_fallback_mtime: $<HTMLInputElement>("opt-fallback-mtime").checked,
    move_local_files: $<HTMLInputElement>("opt-move-local").checked,
    dedup_global_history: $<HTMLInputElement>("opt-dedup-global").checked,
    exiftool_path: $<HTMLInputElement>("exiftool-path").value.trim() || null,
    language: currentLang,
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
  const prevManual = manualSel.value;
  const prevDevAuthor = devAuthorSel.value;

  manualSel.innerHTML = `<option value="">${escapeHtml(tr("optNoAuthor"))}</option>`;
  devAuthorSel.innerHTML = "";

  for (const a of authors) {
    const authorDevices = devices.filter((d) => d.author_id === a.id);
    const devSummary =
      authorDevices.length > 0
        ? `<br><small style="color: var(--muted)">${authorDevices.map((d) => escapeHtml(d.label)).join(" • ")}</small>`
        : "";

    const li = document.createElement("li");
    li.innerHTML = `<div><strong>${escapeHtml(a.name)}</strong> (${authorDevices.length})${devSummary}</div>`;

    const btnGroup = document.createElement("div");
    btnGroup.style.display = "flex";
    btnGroup.style.gap = "6px";

    const addDevBtn = document.createElement("button");
    addDevBtn.className = "btn-secondary";
    addDevBtn.style.padding = "4px 10px";
    addDevBtn.style.fontSize = "12px";
    addDevBtn.textContent = "+";
    addDevBtn.title = tr("secDevicesTitle");
    addDevBtn.onclick = () => {
      devAuthorSel.value = String(a.id);
      $<HTMLInputElement>("dev-make").focus();
    };

    const delBtn = document.createElement("button");
    delBtn.className = "btn-danger";
    delBtn.textContent = tr("btnDelete");
    delBtn.onclick = async () => {
      await invoke("delete_author", { id: a.id });
      await refreshAuthorsAndDevices();
    };

    btnGroup.appendChild(addDevBtn);
    btnGroup.appendChild(delBtn);
    li.appendChild(btnGroup);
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

  if (prevManual && Array.from(manualSel.options).some((o) => o.value === prevManual)) {
    manualSel.value = prevManual;
  }
  if (prevDevAuthor && Array.from(devAuthorSel.options).some((o) => o.value === prevDevAuthor)) {
    devAuthorSel.value = prevDevAuthor;
  }

  const devicesList = $("devices-list");
  devicesList.innerHTML = "";
  for (const d of devices) {
    const li = document.createElement("li");
    const sn = d.serial_number ? ` • SN: ${escapeHtml(d.serial_number)}` : "";
    li.innerHTML = `<div><strong>${escapeHtml(d.label)}</strong><br><small>${escapeHtml(d.make)} ${escapeHtml(d.model)}${sn} → ${escapeHtml(d.author_name || "")}</small></div>`;

    const btnGroup = document.createElement("div");
    btnGroup.style.display = "flex";
    btnGroup.style.gap = "6px";

    const editBtn = document.createElement("button");
    editBtn.className = "btn-secondary";
    editBtn.style.padding = "4px 10px";
    editBtn.style.fontSize = "12px";
    editBtn.textContent = "✎";
    editBtn.onclick = () => {
      editingDeviceId = d.id;
      $<HTMLInputElement>("dev-label").value = d.label;
      $<HTMLInputElement>("dev-make").value = d.make;
      $<HTMLInputElement>("dev-model").value = d.model;
      $<HTMLInputElement>("dev-serial").value = d.serial_number || "";
      devAuthorSel.value = String(d.author_id);
      $<HTMLInputElement>("dev-label").focus();
    };

    const delBtn = document.createElement("button");
    delBtn.className = "btn-danger";
    delBtn.textContent = tr("btnDelete");
    delBtn.onclick = async () => {
      await invoke("delete_device", { id: d.id });
      await refreshAuthorsAndDevices();
    };

    btnGroup.appendChild(editBtn);
    btnGroup.appendChild(delBtn);
    li.appendChild(btnGroup);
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
    clearDryRunResults();
  }
});

$("btn-browse-dest").addEventListener("click", async () => {
  const selected = await open({ directory: true, multiple: false });
  if (typeof selected === "string") {
    $<HTMLInputElement>("dest-root").value = selected;
    markPlanDirty();
  }
});

$("btn-browse-raw-dest").addEventListener("click", async () => {
  const selected = await open({ directory: true, multiple: false });
  if (typeof selected === "string") {
    $<HTMLInputElement>("raw-dest-root").value = selected;
    markPlanDirty();
  }
});

$("btn-browse-video-dest").addEventListener("click", async () => {
  const selected = await open({ directory: true, multiple: false });
  if (typeof selected === "string") {
    $<HTMLInputElement>("video-dest-root").value = selected;
    markPlanDirty();
  }
});

$("btn-refresh-mtp").addEventListener("click", async () => {
  const list = await invoke<MtpDeviceInfo[]>("list_mtp");
  renderMtpSelect(list);
});

$("btn-add-author").addEventListener("click", async () => {
  const input = $<HTMLInputElement>("new-author-name");
  if (!input.value.trim()) return;
  const created = await invoke<Author>("create_author", { name: input.value.trim() });
  input.value = "";
  await refreshAuthorsAndDevices();
  $<HTMLSelectElement>("dev-author").value = String(created.id);
});

$("btn-add-device").addEventListener("click", async () => {
  const make = $<HTMLInputElement>("dev-make").value.trim();
  const model = $<HTMLInputElement>("dev-model").value.trim();
  const rawLabel = $<HTMLInputElement>("dev-label").value.trim();
  const label = rawLabel || [make, model].filter(Boolean).join(" ");
  const serial = $<HTMLInputElement>("dev-serial").value.trim() || null;
  const authorId = Number($<HTMLSelectElement>("dev-author").value);

  if (!authorId) {
    alert(tr("errSelectAuthorFirst"));
    return;
  }
  if (!label) {
    alert(tr("errDeviceFields"));
    return;
  }

  try {
    await invoke("upsert_device", {
      id: editingDeviceId,
      label,
      make,
      model,
      serialNumber: serial,
      authorId,
    });
    editingDeviceId = null;
    $<HTMLInputElement>("dev-label").value = "";
    $<HTMLInputElement>("dev-make").value = "";
    $<HTMLInputElement>("dev-model").value = "";
    $<HTMLInputElement>("dev-serial").value = "";
    await refreshAuthorsAndDevices();

    if (currentPlan) {
      const folderTpl = $<HTMLInputElement>("folder-template").value;
      const fileTpl = $<HTMLInputElement>("filename-template").value;
      if (folderTpl.includes("{Author}") || fileTpl.includes("{Author}")) {
        await runDryRunPlan();
      } else {
        const authorName =
          cachedAuthors.find((a) => a.id === authorId)?.name || "";
        const mLow = make.toLowerCase();
        const modLow = model.toLowerCase();
        const snLow = (serial || "").toLowerCase();
        const writeMissing = $<HTMLInputElement>("opt-write-author").checked;
        let missingCount = 0;
        for (const item of currentPlan.items) {
          const im = (item.detected_make || "").trim().toLowerCase();
          const imod = (item.detected_model || "").trim().toLowerCase();
          const isn = (item.detected_serial || "").trim().toLowerCase();
          const matchesDevice =
            (im === mLow && imod === modLow && (!snLow || isn === snLow)) ||
            (!mLow && (imod === modLow || `${im} ${imod}`.trim() === modLow));
          if (matchesDevice && !item.resolved_author && authorName) {
            item.resolved_author = authorName;
            item.ambiguous_authors = [];
            item.will_write_author = writeMissing;
          }
          if (!item.resolved_author) missingCount += 1;
        }
        currentPlan.missing_author_count = missingCount;
        renderPlan(currentPlan);
      }
    }
  } catch (err) {
    alert(`Błąd zapisu urządzenia: ${err}`);
  }
});

$("btn-save-settings").addEventListener("click", async () => {
  await saveSettingsFromUi();
  await refreshEnvironment();
  alert(tr("settingsSaved"));
});

$("btn-clear-history").addEventListener("click", async () => {
  const removed = await invoke<number>("clear_import_history");
  alert(`${tr("historyCleared")} ${removed}).`);
});

$("btn-browse-db").addEventListener("click", async () => {
  const current = $<HTMLInputElement>("db-path").value.trim() || "importer.db";
  const selected = await save({
    defaultPath: current,
    filters: [{ name: "SQLite", extensions: ["db", "sqlite"] }],
  });
  if (typeof selected === "string") {
    $<HTMLInputElement>("db-path").value = selected;
  }
});

$("btn-apply-db").addEventListener("click", async () => {
  const newPath = $<HTMLInputElement>("db-path").value.trim();
  const copyIfMissing = $<HTMLInputElement>("opt-copy-db").checked;
  try {
    const applied = await invoke<string>("set_db_path", {
      newPath,
      copyIfMissing,
    });
    $<HTMLInputElement>("db-path").value = applied;
    await loadSettingsIntoUi();
    await refreshAuthorsAndDevices();
    await refreshEnvironment();
    clearDryRunResults();
    alert(`${tr("dbApplied")} ${applied}`);
  } catch (err) {
    alert(`${tr("errDbPath")} ${err}`);
  }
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
  if (phase === "indexing") {
    const pct = total > 0 ? Math.min(100, Math.round((current / total) * 100)) : 0;
    $("index-progress-box").classList.remove("hidden");
    $("index-progress-counter").textContent = `${current} / ${total} (${pct}%)`;
    $<HTMLDivElement>("index-progress-fill").style.width = `${pct}%`;
    $("index-progress-file").textContent = current_file;
    return;
  }
  const label = phase === "scanning" ? tr("phaseScanning") : tr("phaseImporting");
  showProgress(label, current, total, current_file);
});

$("btn-browse-archive").addEventListener("click", async () => {
  const selected = await open({ directory: true, multiple: false });
  if (typeof selected === "string") {
    $<HTMLInputElement>("archive-root").value = selected;
  }
});

$("btn-index-archive").addEventListener("click", async () => {
  const rootPath = $<HTMLInputElement>("archive-root").value.trim();
  if (!rootPath) return;
  const btnStart = $<HTMLButtonElement>("btn-index-archive");
  const btnCancel = $<HTMLButtonElement>("btn-cancel-index");
  const resultEl = $("index-result");
  btnStart.disabled = true;
  btnCancel.classList.remove("hidden");
  resultEl.classList.add("hidden");
  $("index-progress-box").classList.remove("hidden");
  $("index-progress-counter").textContent = "0 / 0 (0%)";
  $<HTMLDivElement>("index-progress-fill").style.width = "0%";
  $("index-progress-file").textContent = "";

  try {
    const rep = await invoke<ArchiveIndexReport>("start_archive_index", { rootPath });
    resultEl.classList.remove("hidden");
    const prefix = rep.cancelled ? tr("indexCancelled") : tr("indexDone");
    resultEl.textContent = `${prefix} ${tr("indexStats")} ${rep.scanned} • ${tr("indexNew")} ${rep.newly_indexed} • ${tr("indexSkipped")} ${rep.already_indexed}`;
  } catch (err) {
    alert(`${tr("errIndex")} ${err}`);
  } finally {
    btnStart.disabled = false;
    btnCancel.classList.add("hidden");
    $("index-progress-box").classList.add("hidden");
  }
});

$("btn-cancel-index").addEventListener("click", async () => {
  await invoke("cancel_archive_index");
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
    $("btn-plan").textContent = tr("btnScanning");
    showProgress(tr("phasePrepScan"), 0, 0, "");
    const plan = await invoke<ImportPlanSummary>("plan_import", {
      source,
      manualAuthorOverride: manualAuthor,
      deviceOverrides:
        Object.keys(deviceAuthorOverrides).length > 0 ? deviceAuthorOverrides : null,
    });
    currentPlan = plan;
    planDirty = false;
    renderPlan(plan);
  } catch (err) {
    alert(`${tr("errPlan")} ${err}`);
  } finally {
    hideProgress();
    $("btn-plan").textContent = tr("btnPlan");
  }
}

$("btn-plan").addEventListener("click", runDryRunPlan);

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

async function loadConflictThumb(path: string, thumbId: string, metaId: string) {
  const thumbEl = $(thumbId);
  const metaEl = $(metaId);
  thumbEl.textContent = tr("thumbLoading");
  metaEl.textContent = "";
  try {
    const res = await invoke<{ data_url: string | null; size_bytes: number; ext: string }>(
      "read_file_preview",
      { path },
    );
    metaEl.textContent = `${tr("sizeLabel")} ${formatBytes(res.size_bytes)} • ${tr("typeLabel")} ${res.ext.toUpperCase() || "?"}`;
    if (res.data_url) {
      thumbEl.innerHTML = `<img src="${res.data_url}" alt="Preview" />`;
    } else {
      thumbEl.textContent = `${tr("thumbNoPreview")} .${res.ext || "file"}`;
    }
  } catch {
    thumbEl.textContent = tr("thumbError");
  }
}

function askConflictChoice(
  item: ImportPlanItem,
  remainingCount: number,
): Promise<{ choice: ConflictResolution | null; applyAll: boolean }> {
  return new Promise((resolve) => {
    const modal = $("conflict-modal");
    $("conflict-desc").textContent = tr("conflictDesc");
    $("conflict-src").textContent = item.source_display;
    $("conflict-dst").textContent = item.target_path;
    $("conflict-remaining").textContent = String(remainingCount);
    $<HTMLInputElement>("conflict-apply-all").checked = false;
    modal.classList.remove("hidden");

    void loadConflictThumb(
      item.local_path || item.source_display,
      "conflict-src-thumb",
      "conflict-src-meta",
    );
    void loadConflictThumb(item.target_path, "conflict-dst-thumb", "conflict-dst-meta");

    const finish = (choice: ConflictResolution | null) => {
      const applyAll = $<HTMLInputElement>("conflict-apply-all").checked;
      modal.classList.add("hidden");
      resolve({ choice, applyAll });
    };

    $("btn-conflict-rename").onclick = () => finish("Rename");
    $("btn-conflict-overwrite").onclick = () => finish("Overwrite");
    $("btn-conflict-skip").onclick = () => finish("Skip");
    $("btn-conflict-cancel").onclick = () => finish(null);
  });
}

async function resolvePlanConflicts(plan: ImportPlanSummary): Promise<boolean> {
  const conflicts = plan.items.filter((i) => !i.is_duplicate && i.has_name_conflict);
  for (let idx = 0; idx < conflicts.length; idx++) {
    const item = conflicts[idx];
    if (item.conflict_resolution) continue;

    const remaining = conflicts.length - idx;
    const { choice, applyAll } = await askConflictChoice(item, remaining);
    if (!choice) {
      return false;
    }
    if (applyAll) {
      for (let j = idx; j < conflicts.length; j++) {
        conflicts[j].conflict_resolution = choice;
      }
      break;
    } else {
      item.conflict_resolution = choice;
    }
  }
  return true;
}

$("btn-execute").addEventListener("click", async () => {
  if (!currentPlan) return;
  try {
    $<HTMLButtonElement>("btn-execute").disabled = true;
    if (planDirty) {
      await runDryRunPlan();
      if (!currentPlan || currentPlan.to_import === 0) return;
      $<HTMLButtonElement>("btn-execute").disabled = true;
    }
    const confirmed = await resolvePlanConflicts(currentPlan);
    if (!confirmed) {
      $<HTMLButtonElement>("btn-execute").disabled = false;
      return;
    }
    $<HTMLButtonElement>("btn-execute").textContent = tr("btnImporting");
    showProgress(tr("phasePrepImport"), 0, currentPlan.to_import, "");
    const report = await invoke<ImportExecutionReport>("run_import", { plan: currentPlan });
    const log = $("import-log");
    log.classList.remove("hidden");
    log.innerHTML = `
      <h2>${escapeHtml(tr("reportTitle"))}</h2>
      <p>${escapeHtml(tr("reportImported"))} <strong>${report.imported}</strong> • ${escapeHtml(tr("reportSkipped"))} <strong>${report.skipped_duplicates}</strong> • ${escapeHtml(tr("reportAuthors"))} <strong>${report.authors_written}</strong></p>
      ${report.errors.length ? `<pre>${escapeHtml(report.errors.join("\n"))}</pre>` : ""}
    `;
  } catch (err) {
    alert(`${tr("errImport")} ${err}`);
  } finally {
    hideProgress();
    $<HTMLButtonElement>("btn-execute").textContent = tr("btnExecute");
  }
});

function renderDetectedDevices(plan: ImportPlanSummary) {
  const box = $("detected-devices-box");
  const list = $("detected-devices-list");
  list.innerHTML = "";

  const groups = new Map<
    string,
    {
      key: string;
      make: string;
      model: string;
      serial: string | null;
      count: number;
      assignedAuthor: string | null;
      ambiguousAuthors: string[];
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
      if (existing.ambiguousAuthors.length === 0 && item.ambiguous_authors?.length) {
        existing.ambiguousAuthors = item.ambiguous_authors;
      }
    } else {
      groups.set(key, {
        key,
        make,
        model,
        serial,
        count: 1,
        assignedAuthor: item.resolved_author,
        ambiguousAuthors: item.ambiguous_authors || [],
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
    const isAmbiguous = !g.assignedAuthor && g.ambiguousAuthors.length > 1;
    const statusText = g.assignedAuthor
      ? `→ <strong>${escapeHtml(g.assignedAuthor)}</strong>`
      : isAmbiguous
        ? `<span style="color: var(--warn)">${escapeHtml(tr("ambiguousDevice"))}</span>`
        : `<span style="color: var(--warn)">${escapeHtml(tr("noAssignedAuthor"))}</span>`;

    const info = document.createElement("div");
    info.className = "detected-device-info";
    info.innerHTML = `<strong>${escapeHtml(labelText)}</strong>${snText} (${g.count} ${escapeHtml(tr("filesWord"))}) ${statusText}`;
    row.appendChild(info);

    if (!g.assignedAuthor) {
      const actions = document.createElement("div");
      actions.className = "detected-device-actions";

      if (isAmbiguous) {
        const sel = document.createElement("select");
        for (const name of g.ambiguousAuthors) {
          const opt = document.createElement("option");
          opt.value = name;
          opt.textContent = name;
          sel.appendChild(opt);
        }
        for (const a of cachedAuthors) {
          if (!g.ambiguousAuthors.includes(a.name)) {
            const opt = document.createElement("option");
            opt.value = a.name;
            opt.textContent = a.name;
            sel.appendChild(opt);
          }
        }

        const btn = document.createElement("button");
        btn.className = "btn-warn";
        btn.textContent = tr("btnUseForImport");
        btn.onclick = async () => {
          deviceAuthorOverrides[g.key] = sel.value;
          await runDryRunPlan();
        };
        actions.appendChild(sel);
        actions.appendChild(btn);
      } else {
        if (cachedAuthors.length > 0) {
          const sel = document.createElement("select");
          for (const a of cachedAuthors) {
            const opt = document.createElement("option");
            opt.value = String(a.id);
            opt.textContent = a.name;
            sel.appendChild(opt);
          }

          const btn = document.createElement("button");
          btn.className = "btn-primary";
          btn.textContent = tr("btnAssignAuthor");
          btn.onclick = async () => {
            btn.disabled = true;
            btn.textContent = tr("btnSaving");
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
              btn.textContent = tr("btnAssignAuthor");
            }
          };

          actions.appendChild(sel);
          actions.appendChild(btn);
        }

        const tabBtn = document.createElement("button");
        tabBtn.className = "btn-secondary";
        tabBtn.textContent = tr("btnAssignInTab");
        tabBtn.onclick = () => {
          editingDeviceId = null;
          $<HTMLInputElement>("dev-label").value = labelText;
          $<HTMLInputElement>("dev-make").value = g.make;
          $<HTMLInputElement>("dev-model").value = g.model;
          $<HTMLInputElement>("dev-serial").value = g.serial || "";
          activateTab("authors");
          if (cachedAuthors.length === 0) {
            $<HTMLInputElement>("new-author-name").focus();
          } else {
            $<HTMLSelectElement>("dev-author").focus();
          }
        };
        actions.appendChild(tabBtn);
      }
      row.appendChild(actions);
    }

    list.appendChild(row);
  }
}

interface TreeNode {
  name: string;
  directFiles: number;
  children: Map<string, TreeNode>;
}

let lastUniqueTargetFolders: string[] = [];

function renderFolderTree(plan: ImportPlanSummary) {
  const container = $("folder-tree");
  container.innerHTML = "";
  const root: TreeNode = { name: "", directFiles: 0, children: new Map() };
  const uniqueDirs = new Set<string>();

  for (const item of plan.items) {
    if (item.is_duplicate) continue;
    const norm = item.target_path.replace(/\\/g, "/");
    const lastSlash = norm.lastIndexOf("/");
    const dirPath = lastSlash >= 0 ? norm.slice(0, lastSlash) : ".";
    uniqueDirs.add(item.target_path.slice(0, Math.max(0, item.target_path.lastIndexOf("\\") >= 0 ? item.target_path.lastIndexOf("\\") : item.target_path.lastIndexOf("/"))));

    const segments = dirPath.split("/").filter(Boolean);
    let cursor = root;
    for (const seg of segments) {
      let child = cursor.children.get(seg);
      if (!child) {
        child = { name: seg, directFiles: 0, children: new Map() };
        cursor.children.set(seg, child);
      }
      cursor = child;
    }
    cursor.directFiles += 1;
  }

  lastUniqueTargetFolders = Array.from(uniqueDirs).filter(Boolean).sort();

  if (root.children.size === 0) {
    container.innerHTML = `<span class="hint">${escapeHtml(tr("noNewFilesTree"))}</span>`;
    return;
  }

  function buildUl(node: TreeNode, isRoot: boolean): HTMLUListElement {
    const ul = document.createElement("ul");
    ul.className = isRoot ? "tree-list tree-root" : "tree-list";
    const sorted = Array.from(node.children.values()).sort((a, b) =>
      a.name.localeCompare(b.name, currentLang),
    );
    for (const child of sorted) {
      const li = document.createElement("li");
      li.className = "tree-node";
      const countBadge =
        child.directFiles > 0
          ? ` <span class="tree-count">(${child.directFiles} ${escapeHtml(tr("newFilesCount"))})</span>`
          : "";
      li.innerHTML = `📁 <strong>${escapeHtml(child.name)}</strong>${countBadge}`;
      if (child.children.size > 0) {
        li.appendChild(buildUl(child, false));
      }
      ul.appendChild(li);
    }
    return ul;
  }

  container.appendChild(buildUl(root, true));
}

$("btn-copy-folders").addEventListener("click", async () => {
  if (lastUniqueTargetFolders.length === 0) return;
  try {
    await navigator.clipboard.writeText(lastUniqueTargetFolders.join("\n"));
    $("btn-copy-folders").textContent = tr("btnCopied");
    setTimeout(() => {
      $("btn-copy-folders").textContent = tr("btnCopyFolders");
    }, 1500);
  } catch (err) {
    alert(`Nie udało się skopiować do schowka: ${err}`);
  }
});

function renderPlan(plan: ImportPlanSummary) {
  $("plan-summary").classList.remove("hidden");
  $("sum-total").textContent = String(plan.total_scanned);
  $("sum-images").textContent = String(plan.image_count);
  $("sum-raw").textContent = String(plan.raw_count);
  $("sum-videos").textContent = String(plan.video_count);
  $("sum-import").textContent = String(plan.to_import);
  $("sum-dups").textContent = String(plan.duplicates);
  $("sum-conflicts").textContent = String(plan.conflicts_count);
  $("sum-nodate").textContent = String(plan.unknown_date_count);
  $("sum-noauthor").textContent = String(plan.missing_author_count);

  const hasImages = plan.image_count > 0;
  const hasRaw = plan.raw_count > 0;
  const hasVideos = plan.video_count > 0;
  const typesCount = [hasImages, hasRaw, hasVideos].filter(Boolean).length;

  syncMediaModeOptions(hasImages, hasRaw, hasVideos);
  updateMediaSubgroupsVisibility();
  $("media-mode-warn").classList.toggle("hidden", typesCount < 2);

  renderDetectedDevices(plan);
  renderFolderTree(plan);
  renderPlanTable(plan);
  $<HTMLButtonElement>("btn-execute").disabled = plan.to_import === 0;
}

function getItemSortValue(item: ImportPlanItem, key: SortKey): string {
  switch (key) {
    case "source":
      return item.source_display;
    case "date":
      return item.timestamp_display || "";
    case "device":
      return [item.detected_make, item.detected_model].filter(Boolean).join(" ");
    case "author":
      return item.resolved_author || "";
    case "target":
      return item.target_path;
    case "status":
      return item.is_duplicate
        ? tr("statusDuplicate")
        : item.has_name_conflict
          ? tr("statusConflict")
          : tr("statusImport");
  }
}

function renderPlanTable(plan: ImportPlanSummary) {
  const items = [...plan.items];
  if (sortKey) {
    const k = sortKey;
    items.sort((a, b) => {
      const va = getItemSortValue(a, k);
      const vb = getItemSortValue(b, k);
      const cmp = va.localeCompare(vb, currentLang, { numeric: true, sensitivity: "base" });
      return sortAsc ? cmp : -cmp;
    });
  }

  document.querySelectorAll<HTMLElement>("th.sortable").forEach((th) => {
    const ind = th.querySelector(".sort-ind");
    if (!ind) return;
    ind.textContent = th.dataset.sort === sortKey ? (sortAsc ? "▲" : "▼") : "";
  });

  const tbody = $("plan-tbody");
  tbody.innerHTML = "";
  for (const item of items.slice(0, 500)) {
    const row = document.createElement("tr");
    const dev = [item.detected_make, item.detected_model].filter(Boolean).join(" ") || "—";
    const author = item.resolved_author
      ? `${escapeHtml(item.resolved_author)}${item.will_write_author ? " (+EXIF)" : ""}`
      : "—";
    const status = item.is_duplicate
      ? tr("statusDuplicate")
      : item.has_name_conflict
        ? tr("statusConflict")
        : tr("statusImport");
    row.innerHTML = `
      <td>${escapeHtml(item.source_display)}</td>
      <td>${escapeHtml(item.timestamp_display || tr("noDate"))}</td>
      <td>${escapeHtml(dev)}</td>
      <td>${author}</td>
      <td>${escapeHtml(item.target_path)}</td>
      <td>${status}</td>
    `;
    tbody.appendChild(row);
  }
}

document.querySelectorAll<HTMLElement>("th.sortable").forEach((th) => {
  th.addEventListener("click", () => {
    const key = th.dataset.sort as SortKey;
    if (sortKey === key) {
      sortAsc = !sortAsc;
    } else {
      sortKey = key;
      sortAsc = true;
    }
    if (currentPlan) {
      renderPlanTable(currentPlan);
    }
  });
});

function escapeHtml(str: string): string {
  return str
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

$<HTMLSelectElement>("lang-select").value = currentLang;
applyStaticTranslations(currentLang);

$<HTMLSelectElement>("lang-select").addEventListener("change", async () => {
  currentLang = $<HTMLSelectElement>("lang-select").value as Lang;
  localStorage.setItem("media_importer_lang", currentLang);
  applyStaticTranslations(currentLang);
  await saveSettingsFromUi();
  await refreshEnvironment();
  await refreshAuthorsAndDevices();
  if (currentPlan) {
    renderPlan(currentPlan);
  } else {
    syncMediaModeOptions(false, false, false);
  }
});

// Init
(async () => {
  $<HTMLInputElement>("db-path").value = await invoke<string>("get_db_path");
  await loadSettingsIntoUi();
  await refreshAuthorsAndDevices();
  await refreshEnvironment();
})();
