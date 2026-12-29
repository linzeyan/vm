const demo = document.querySelector(".demo");
const find = (selector) => demo.querySelector(selector);
const explorer = find(".explorer"), terminal = find(".terminal");
const log = find(".log"), form = find("form"), input = find("input"), text = find(".text");
const list = find(".files"), make = find(".make");
const [driveC, driveV] = find(".drives").children;

const users = "/mnt/c/Users/me/";
const drives = {
  C: { path: "C:\\Users\\me", title: "me", files: new Map([["Downloads", true], ["report.csv", false]]) },
  V: { path: "V:\\home\\dev", title: "dev", files: new Map([["app", true]]) },
};
let shown = "V";
let fresh = "app";

function show(letter) {
  shown = letter;
  const { path, title, files } = drives[letter];
  driveC.setAttribute("aria-pressed", letter === "C");
  driveV.setAttribute("aria-pressed", letter === "V");
  explorer.querySelector(".name").textContent = title;
  find(".path").textContent = path;
  list.replaceChildren(...[...files].sort(([a, x], [b, y]) => y - x || a.localeCompare(b)).map(([name, folder]) => {
    const item = document.createElement("li");
    item.innerHTML = `<svg aria-hidden="true"><use href="#${folder ? "folder" : "file"}"/></svg>`;
    item.append(name);
    item.classList.toggle("new", name === fresh);
    return item;
  }));
  list.querySelector(".new")?.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function raise(front) {
  explorer.classList.toggle("front", front === explorer);
  terminal.classList.toggle("front", front === terminal);
}

function print(...parts) {
  const line = document.createElement("p");
  line.append(...parts);
  log.append(line);
  while (log.childElementCount > 100) log.firstChild.remove();
  text.scrollTop = text.scrollHeight;
  return line;
}

function mark(tag, content, name = "") {
  const e = document.createElement(tag);
  e.textContent = content;
  e.className = name;
  return e;
}

function changed(letter, name) {
  fresh = name;
  setTimeout(() => show(letter), 450);
}

function locate(path) {
  const inC = path.startsWith(users);
  const name = path.replace(inC ? users : /^(\.\/|~\/|\/home\/dev\/)/, "").replace(/\/$/, "");
  return { letter: inC ? "C" : "V", files: drives[inC ? "C" : "V"].files, name: name === "." || name === "~" ? "" : name };
}

const commands = {
  ls([path = ""]) {
    const { files, name } = locate(path === users.slice(0, -1) ? users : path);
    if (name && !files.has(name)) return print(`ls: cannot access '${path}': No such file or directory`);
    if (name && files.get(name)) return;
    const names = name ? [name] : [...files.keys()].sort();
    if (names.length) print(...names.flatMap((n) => [mark("span", /[ ()]/.test(n) ? `'${n}'` : n, files.get(n) ? "dir" : ""), "  "]));
  },
  mkdir([path]) {
    if (!path) return print("mkdir: missing operand");
    const { letter, files, name } = locate(path);
    if (files.has(name)) return print(`mkdir: cannot create directory ‘${path}’: File exists`);
    files.set(name, true);
    changed(letter, name);
  },
  touch([path]) {
    if (!path) return print("touch: missing file operand");
    const { letter, files, name } = locate(path);
    if (!files.has(name)) files.set(name, false);
    changed(letter, name);
  },
  rm(args) {
    const path = args.find((a) => !a.startsWith("-"));
    if (!path) return print("rm: missing operand");
    const { letter, files, name } = locate(path);
    if (!files.has(name)) return print(`rm: cannot remove '${path}': No such file or directory`);
    if (files.get(name) && !args.some((a) => /^-\w*r/i.test(a))) return print(`rm: cannot remove '${path}': Is a directory`);
    files.delete(name);
    changed(letter, "");
  },
  cp([from, to]) {
    if (!from || !to) return print("cp: missing file operand");
    const source = locate(from), target = locate(to);
    if (!source.files.has(source.name)) return print(`cp: cannot stat '${from}': No such file or directory`);
    if (source.files.get(source.name)) return print(`cp: -r not specified; omitting directory '${from}'`);
    const name = !target.name || target.files.get(target.name) ? source.name : target.name;
    if (!target.files.get(target.name)) target.files.set(name, false);
    changed(target.letter, name);
  },
  "explorer.exe"() {
    show("V");
    raise(explorer);
  },
  pwd: () => print("/home/dev"),
  clear: () => log.replaceChildren(),
};

function run(line) {
  raise(terminal);
  print(mark("i", "dev@dev:~$"), " ", mark("b", line));
  const [name, ...args] = line.trim().split(/\s+/);
  if (Object.hasOwn(commands, name)) commands[name](args);
  else if (name) print("這個示範只認得 ls、mkdir、touch、cp、rm 和 explorer.exe。");
}

const end = log.innerHTML;
let playing = false;

function stop() {
  if (!playing) return;
  playing = false;
  log.removeAttribute("aria-live");
  log.innerHTML = end;
  terminal.classList.remove("windows");
  terminal.querySelector(".name").textContent = "dev@dev: ~";
  driveV.hidden = form.hidden = false;
  fresh = "app";
  drives.V.files.set("app", true);
  show("V");
  text.scrollTop = text.scrollHeight;
}

async function play() {
  playing = true;
  const wait = (ms) => new Promise((go, no) => setTimeout(() => (playing ? go() : no()), ms));
  const type = async (prompt, line) => {
    const typed = mark("b", "", "typing");
    print(prompt, " ", typed);
    await wait(500);
    for (const letter of line) {
      typed.textContent += letter;
      await wait(55);
    }
    await wait(250);
    typed.className = "";
  };
  log.setAttribute("aria-live", "off");
  log.replaceChildren();
  terminal.classList.add("windows");
  terminal.querySelector(".name").textContent = "Windows PowerShell";
  driveV.hidden = form.hidden = true;
  drives.V.files.clear();
  show("C");
  try {
    await type("PS C:\\Users\\me>", "vm new dev");
    print("starting dev");
    await wait(1100);
    print("dev is ready after 20 s");
    print("open a shell with: vm shell dev");
    driveV.hidden = false;
    show("V");
    await wait(500);
    await type("PS C:\\Users\\me>", "vm shell dev");
    terminal.classList.remove("windows");
    terminal.querySelector(".name").textContent = "dev@dev: ~";
    await type(mark("i", "dev@dev:~$"), "mkdir app");
    stop();
  } catch {}
}

raise(terminal);
demo.addEventListener("pointerdown", stop);
demo.addEventListener("focusin", stop);
explorer.addEventListener("pointerdown", () => raise(explorer));
explorer.addEventListener("focusin", () => raise(explorer));
terminal.addEventListener("pointerdown", () => raise(terminal));
text.addEventListener("click", () => getSelection().isCollapsed && input.focus({ preventScroll: true }));
driveC.addEventListener("click", () => show("C"));
driveV.addEventListener("click", () => show("V"));
make.addEventListener("click", () => {
  const { files } = drives[shown];
  let name = "新增資料夾";
  for (let i = 2; files.has(name); i++) name = `新增資料夾 (${i})`;
  files.set(name, true);
  fresh = name;
  show(shown);
});
form.addEventListener("submit", (e) => {
  e.preventDefault();
  run(input.value);
  input.value = "";
});
find(".try").addEventListener("click", (e) => {
  const button = e.target.closest("button");
  if (button) run(button.textContent);
});
if (matchMedia("(prefers-reduced-motion: no-preference)").matches) play();
