import assert from "node:assert/strict";
import { join } from "node:path";
import { attach } from "@graffitty/playwright";

// No window shows the pane: the compositor must stay live for a screenshot.
const connection = await attach();
try {
  assert.equal(await connection.page.evaluate(() => window.ownerProof), "graffitty-owned");
  const png = await connection.page.screenshot({
    path: join(process.env.GRAFFITTY_PLAYWRIGHT_TEST_DIR, "background-page.png"), timeout: 10_000,
  });
  assert.equal(png.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  assert.ok(png.readUInt32BE(16) > 0 && png.readUInt32BE(20) > 0);
  console.log("PASS: an undisplayed pane keeps its compositor live for screenshots");
} finally {
  await connection.detach();
}
