import { render } from "solid-js/web";
import App from "./App";
import { installNativeFeel } from "./nativeFeel";
import "@fontsource-variable/inter";
import "./theme.css";
import "./app.css";

const root = document.getElementById("root");
if (!root) throw new Error("missing #root element");

installNativeFeel();
render(() => <App />, root);
