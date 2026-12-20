import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { applyTheme, prefs } from "./lib/stores/prefs.svelte";

applyTheme(prefs.theme);
void prefs.initLanguage();

const target = document.getElementById("app");
if (!target) throw new Error("#app fehlt");
export default mount(App, { target });
