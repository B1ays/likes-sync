// Sign-in page of the web interface. Posts the password to the daemon; the
// session cookie it sets is HttpOnly, this script never sees it.
const form = document.getElementById("form");
const input = document.getElementById("password");
const field = input.parentElement;
const reveal = document.getElementById("reveal");
const error = document.getElementById("error");
const submit = document.getElementById("submit");

function showError(text, wrong = false) {
  error.textContent = text;
  field.classList.toggle("wrong", wrong);
  input.setAttribute("aria-invalid", String(wrong));
}

function setRevealed(on) {
  input.type = on ? "text" : "password";
  reveal.setAttribute("aria-pressed", String(on));
}

// Too many wrong passwords: counts down on the button until the next attempt.
function lock(seconds) {
  const until = Date.now() + seconds * 1000;
  showError("Слишком много неверных попыток");
  input.value = "";
  input.disabled = submit.disabled = reveal.disabled = true;
  const tick = () => {
    const left = Math.ceil((until - Date.now()) / 1000);
    if (left > 0) {
      submit.textContent = `Повторить через ${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;
      return;
    }
    clearInterval(timer);
    showError("");
    submit.textContent = "Войти";
    input.disabled = submit.disabled = reveal.disabled = false;
    input.focus();
  };
  const timer = setInterval(tick, 500);
  tick();
}

// Already signed in on this device: straight to the program.
fetch("/api/v1/auth/session", { credentials: "same-origin" }).then((r) => {
  if (r.ok) location.replace("/");
}).catch(() => {});

reveal.addEventListener("click", () => {
  setRevealed(input.type === "password");
  input.focus();
});

form.addEventListener("submit", async (e) => {
  e.preventDefault();
  if (submit.disabled) return;
  const password = input.value;
  if (!password) {
    showError("Введите пароль", true);
    input.focus();
    return;
  }
  submit.disabled = true;
  showError("");
  // browsers offer to save the password only from a password field
  setRevealed(false);
  try {
    const r = await fetch("/api/v1/auth/login", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ password }),
    });
    if (r.status === 204) {
      location.replace("/");
      return;
    }
    if (r.status === 429) {
      lock(Number(r.headers.get("retry-after")) || 60);
      return;
    }
    const message = (await r.json().catch(() => null))?.error;
    showError(message || "Не удалось войти. Попробуйте ещё раз", r.status === 401);
    submit.disabled = false;
    input.select();
  } catch {
    showError("Программа не отвечает. Проверьте, что Likes Sync запущена");
    submit.disabled = false;
  }
});
