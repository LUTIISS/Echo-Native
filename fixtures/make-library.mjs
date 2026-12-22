// Writes a made-up library in Echo's on-disk format. Tests and screenshots use it, never a real library.
import fs from "node:fs";
import path from "node:path";

const root = path.join(import.meta.dirname, "library", ".echo");
fs.rmSync(root, { recursive: true, force: true });
fs.mkdirSync(path.join(root, "media"), { recursive: true });

const id = (n) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const folders = [
  { id: id(901), name: "Работа", parentId: null, color: null, createdAt: "2026-11-20T09:00:00.000Z", order: 0 },
  { id: id(902), name: "Созвоны", parentId: id(901), color: null, createdAt: "2026-11-20T09:01:00.000Z", order: 0 },
  { id: id(903), name: "Учёба", parentId: null, color: null, createdAt: "2026-11-21T09:00:00.000Z", order: 1 },
];
const tags = [
  { id: id(801), name: "важное", color: "#ef4444" },
  { id: id(802), name: "дизайн", color: "#3b82f6" },
  { id: id(803), name: "идеи", color: "#22c55e" },
];
fs.writeFileSync(path.join(root, "_metadata.json"), JSON.stringify({ folders, tags }, null, 2));

const dialogue = [
  ["others", "Всем привет, давайте начнём. Сегодня хочу пройтись по редизайну карточки товара и решить, что берём в релиз."],
  ["me", "Привет. Я подготовил два варианта, первый ближе к текущему, второй смелее."],
  ["others", "Давай начнём с первого, чтобы понимать, что меняется для покупателя."],
  ["me", "Главное изменение: цена и кнопка всегда на экране, даже когда человек листает отзывы."],
  ["others", "А что с фотографиями? На телефоне их почти никто не открывает на весь экран."],
  ["me", "Поэтому галерея теперь листается прямо в карточке, а по нажатию открывается крупно."],
  ["others", "Хорошо. Мне важно, чтобы это не замедлило загрузку, у нас и так тяжёлая страница."],
  ["me", "Картинки грузятся по одной, первая сразу, остальные по мере листания."],
  ["others", "Тогда берём первый вариант. Второй давайте проверим на маленькой группе пользователей."],
  ["me", "Договорились. Подготовлю макеты и список вопросов для теста к четвергу."],
  ["others", "Отлично. И ещё вопрос по доступности: контраст у серых подписей проходит?"],
  ["me", "Сейчас не везде. Я поправлю два оттенка, разница почти незаметна, а проверку пройдём."],
  ["others", "Супер. Тогда я закладываю неделю на разработку и ещё два дня на проверку."],
  ["me", "Звучит реалистично. Если что-то выяснится на тесте, успеем поправить."],
  ["others", "Всё, решили. Спасибо, до четверга."],
];
const entry = (n, fileName, createdAt, seconds, extra = {}) => {
  const lines = extra.lines ?? dialogue;
  const step = seconds / (lines.length + 1);
  const segments = lines.map(([speaker, text], i) => ({
    id: id(n * 1000 + i),
    startTime: Math.round(i * step * 10) / 10,
    endTime: Math.round((i + 0.9) * step * 10) / 10,
    text,
    ...(extra.meeting ? { speaker } : {}),
  }));
  const text = segments.map((s) => s.text).join(" ");
  return {
    id: id(n),
    fileName,
    fileExtension: path.extname(fileName).slice(1) || null,
    sourceFilePath: `/fixtures/${fileName}`,
    createdAt,
    detectedLanguage: extra.language ?? "Russian",
    audioDuration: seconds,
    transcriptionDuration: Math.round((seconds / 14.6) * 10) / 10,
    wordCount: text.split(/\s+/).length,
    characterCount: text.replace(/\s/g, "").length,
    segments,
    folderId: extra.folder ?? null,
    tagIds: extra.tags ?? [],
    ...(extra.meeting ? { kind: "meeting" } : {}),
  };
};

const entries = [
  entry(1, "Созвон по редизайну.m4a", "2026-12-22T09:30:00.000Z", 1892, { folder: id(902), tags: [id(801), id(802)], meeting: true }),
  entry(2, "Интервью с пользователем.m4a", "2026-12-22T07:10:00.000Z", 2710, { tags: [id(802)] }),
  entry(3, "Голосовая заметка.m4a", "2026-12-21T18:42:00.000Z", 74, { tags: [id(803)], lines: dialogue.slice(3, 6) }),
  entry(4, "Подкаст о типографике.mp3", "2026-12-18T12:00:00.000Z", 3605),
  entry(5, "Лекция. Сетки и ритм.mov", "2026-12-10T10:00:00.000Z", 5340, { folder: id(903) }),
  entry(6, "Планёрка.wav", "2026-12-07T08:00:00.000Z", 915, { folder: id(902) }),
  entry(7, "Interview draft EN.webm", "2026-11-28T15:20:00.000Z", 1260, {
    language: "English",
    lines: [["others", "Thanks for joining. Let us start with how you usually plan your week."], ["me", "Mostly on paper, then I move it into the calendar on Monday morning."]],
  }),
];
for (const e of entries) fs.writeFileSync(path.join(root, `${e.id}.json`), JSON.stringify(e, null, 2));
console.log(`${entries.length} entries, ${folders.length} folders, ${tags.length} tags`);
