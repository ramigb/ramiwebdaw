import { expect, test } from "@playwright/test";
import { engine } from "./firstTime.helpers";

test("first-time user adds Pandora in Mixer, loads a preset, and compiles custom DSP", async ({
  page,
}) => {
  await page.goto("/");
  await engine(page, { cmd: "new_project", args: {} });
  await page.reload();

  // Open Mixer view via visible tab
  await page.getByTestId("view-tab-mixer").click();
  await expect(page.getByTestId("mixer")).toBeVisible();

  // Add Pandora insert on master strip (always present on default project)
  const addFx = page.getByTestId("fx-add-master");
  await expect(addFx).toBeVisible();
  await addFx.selectOption("pandora");

  // Locate the newly added Pandora slot's Edit button and open it in the bottom FX tab
  const editBtn = page
    .getByRole("button", { name: "Edit Pandora parameters" })
    .last();
  await expect(editBtn).toBeVisible();
  const rowId = (await editBtn.getAttribute("data-testid"))!.replace(
    "fx-edit-",
    "",
  );
  await editBtn.click();

  // Bottom detail strip switches to the FX tab and hosts Pandora controls with full width
  await expect(page.getByTestId("detail-tab-fx")).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const detailStrip = page.getByTestId("detail-strip");
  await expect(
    detailStrip.getByTestId(`pandora-controls-${rowId}`),
  ).toBeVisible();
  await expect(
    detailStrip.getByTestId(`pandora-status-${rowId}`),
  ).toBeVisible();
  const stripBox = await page.getByTestId("strip-master").boundingBox();
  const pandoraBox = await detailStrip
    .getByTestId(`pandora-controls-${rowId}`)
    .boundingBox();
  expect(stripBox).not.toBeNull();
  expect(pandoraBox).not.toBeNull();
  expect(pandoraBox!.width).toBeGreaterThan(stripBox!.width * 2);

  // Load built-in Tape Grit & Tilt preset from library dropdown
  await page
    .getByTestId(`pandora-preset-${rowId}`)
    .selectOption("builtin_tape_grit");
  await expect(page.getByTestId(`fx-param-${rowId}-drive`)).toBeVisible();
  await expect(page.getByTestId(`fx-param-${rowId}-tone`)).toBeVisible();

  // Open docked code editor, write custom DSP code, and compile & apply
  await page.getByTestId(`pandora-toggle-code-${rowId}`).click();
  const editor = page.getByTestId(`pandora-code-${rowId}`);
  await expect(editor).toBeVisible();
  await editor.fill(
    `name "Soft Warmth";\nparam warmth "Warmth" = 2.5 [1.0..10.0];\nfn process(in_l, in_r) {\n  out_l = tanh(in_l * warmth) / warmth;\n  out_r = tanh(in_r * warmth) / warmth;\n}\n`,
  );
  await page.getByTestId(`pandora-apply-${rowId}`).click();

  // Auto-generated parameter control for `warmth` appears and compile note is OK
  await expect(page.getByTestId(`fx-param-${rowId}-warmth`)).toBeVisible();
  await expect(
    page.getByTestId(`pandora-compile-note-${rowId}`),
  ).toContainText("Compiled");
  await expect(page.getByTestId("strip-error-master")).toHaveCount(0);

  // Switching to Instrument tab and back to FX tab preserves the inspected effect
  await page.getByTestId("detail-tab-instrument").click();
  await expect(page.getByTestId("detail-tab-instrument")).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByTestId("fx-panel")).toHaveCount(0);
  await page.getByTestId("detail-tab-fx").click();
  await expect(page.getByTestId(`pandora-controls-${rowId}`)).toBeVisible();
});
