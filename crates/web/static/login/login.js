// Sign-in page of the library in a browser. Posts the password to the daemon;
// the session cookie it sets is HttpOnly, this script never sees it.
const form = document.getElementById("form");
const input = document.getElementById("password");
const error = document.getElementById("error");
const submit = document.getElementById("submit");

function showError(text) {
  error.textContent = text;
  error.hidden = !text;
}

// Already signed in on this device: straight to the library.
fetch("/api/v1/auth/session", { credentials: "same-origin" }).then((r) => {
  if (r.ok) location.replace("/");
}).catch(() => {});

form.addEventListener("submit", async (e) => {
  e.preventDefault();
  const password = input.value;
  if (!password) {
    showError("Введите пароль");
    input.focus();
    return;
  }
  submit.disabled = true;
  showError("");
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
    const text = (await r.text()).trim();
    showError(r.status === 401 ? "Неверный пароль" : text || "Не удалось войти. Попробуйте ещё раз");
    input.select();
  } catch {
    showError("Программа не отвечает. Проверьте, что Likes Sync запущена");
  } finally {
    submit.disabled = false;
  }
});
