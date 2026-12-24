import { expect, test } from "bun:test";
import { Glob } from "bun";
import { join } from "node:path";

const root = join(import.meta.dir, "../../../..");
const SOURCES = ["packages/interface/src", "packages/wingdrive-primitives/src", "packages/wingdrive-ai/src", "apps/tauri/src"];

const PALETTE =
  "white|black|gray|zinc|neutral|stone|slate|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose";
const FIXED = new RegExp(
  `\\b(?:bg|text|border|ring|fill|stroke|from|via|to|divide|outline|decoration|caret|accent|placeholder)-(?:${PALETTE})(?:-\\d{2,3})?\\b|["'\`(\\[:]\\s*#[0-9a-fA-F]{6}\\b|\\brgba?\\(\\s*\\d|\\bhsla?\\(\\s*\\d`,
  "g"
);

const MEDIA = "sits on a photo, a video or a mesh, which is on black in every theme";
const SCRIM = "darkens what is behind a dialog, in every theme";
const SHADOW = "a shadow";
const TAG = "a color that the person chose for a tag or a wing, or the first one offered";
const KIND = "tells kinds of file apart, the same in every theme";
const EDITOR = "a value for the theme editor to start from, not a color of the interface";
const QR = "a scrim, and white behind a QR code so that a camera can read it";
const SWATCH = "the palette page draws the raw Tailwind grays";

/**
 * Files that may hold a color that is not a theme token, why, and how many. A theme cannot change these colors, so
 * the list only gets shorter: use a token (`docs/react/ui/colors.mdx`) in new code.
 */
const ALLOWED: Record<string, [reason: string, count: number]> = {
  "packages/interface/src/Settings/pages/AppearanceSettings.tsx": [EDITOR, 1],
  "packages/interface/src/Settings/theme/ColorField.tsx": [EDITOR, 1],
  "packages/interface/src/Settings/theme/ThemeEditor.tsx": [EDITOR, 3],
  "packages/interface/src/Wingbot/WingbotLayout.tsx": [SCRIM, 4],
  "packages/interface/src/Wingbot/routes/ScheduleRoute.tsx": [SWATCH, 4],
  "packages/interface/src/components/Inspector/LocationMap.tsx": [SHADOW, 1],
  "packages/interface/src/components/Inspector/variants/FileInspector.tsx": [TAG, 2],
  "packages/interface/src/components/Inspector/variants/MultiFileInspector.tsx": [TAG, 1],
  "packages/interface/src/components/JobManager/components/SpeedGraph.tsx": [SHADOW, 1],
  "packages/interface/src/components/QuickPreview/ContentRenderer.tsx": [MEDIA, 6],
  "packages/interface/src/components/QuickPreview/MeshViewer.tsx": [MEDIA, 8],
  "packages/interface/src/components/QuickPreview/MetadataPanel.tsx": [TAG, 1],
  "packages/interface/src/components/QuickPreview/PdfViewer.tsx": [MEDIA, 1],
  "packages/interface/src/components/QuickPreview/QuickPreviewFullscreen.tsx": [MEDIA, 12],
  "packages/interface/src/components/QuickPreview/QuickPreviewModal.tsx": [SCRIM, 1],
  "packages/interface/src/components/QuickPreview/Subtitles.tsx": [MEDIA, 2],
  "packages/interface/src/components/QuickPreview/TimelineScrubber.tsx": [MEDIA, 4],
  "packages/interface/src/components/QuickPreview/VideoControls.tsx": [MEDIA, 24],
  "packages/interface/src/components/QuickPreview/VideoPlayer.tsx": [MEDIA, 6],
  "packages/interface/src/components/Tags/TagSelector.tsx": [TAG, 1],
  "packages/interface/src/components/Tags/tagColor.ts": [TAG, 12],
  "packages/interface/src/components/WingsSidebar/CreateWingModal.tsx": [TAG, 8],
  "packages/interface/src/components/WingsSidebar/TagsGroup.tsx": [TAG, 2],
  "packages/interface/src/components/WingsSidebar/WingCustomizationPanel.tsx": [SCRIM, 1],
  "packages/interface/src/components/modals/PairingModal.tsx": [QR, 2],
  "packages/interface/src/components/overlays/DaemonDisconnectedOverlay.tsx": [SCRIM, 1],
  "packages/interface/src/routes/explorer/File/ThumbstripScrubber.tsx": [MEDIA, 1],
  "packages/interface/src/routes/explorer/TagAssignmentMode.tsx": [TAG, 3],
  "packages/interface/src/routes/explorer/views/GridView/FileCard.tsx": [TAG, 1],
  "packages/interface/src/routes/explorer/views/KnowledgeView.tsx": [TAG, 1],
  "packages/interface/src/routes/explorer/views/ListView/TableRow.tsx": [TAG, 1],
  "packages/interface/src/routes/explorer/views/MediaView/DateHeader.tsx": [MEDIA, 2],
  "packages/interface/src/routes/explorer/views/MediaView/MediaViewItem.tsx": [MEDIA, 5],
  "packages/interface/src/routes/explorer/views/SizeView/SizeCircle.tsx": [KIND, 8],
  "packages/interface/src/routes/file-kinds/index.tsx": [KIND, 27],
  "packages/interface/src/routes/sources/Adapters.tsx": [SCRIM, 1],
  "packages/interface/src/routes/sources/SourceDetail.tsx": [SCRIM, 1],
  "packages/interface/src/windows/DemoWindow.tsx": [SCRIM, 1],
  "packages/wingdrive-primitives/src/Dialog.tsx": [SCRIM, 1],
};

test("a component takes its colors from the theme", async () => {
  const found: Record<string, number> = {};
  for (const source of SOURCES) {
    for await (const match of new Glob("**/*.{ts,tsx}").scan(join(root, source))) {
      const file = match.replaceAll("\\", "/");
      const path = `${source}/${file}`;
      if (/\.(test|stories)\.tsx?$|__tests__|\/interface\/src\/theme\//.test(path)) continue;
      const count = ((await Bun.file(join(root, path)).text()).match(FIXED) ?? []).length;
      if (count) found[path] = count;
    }
  }
  const allowed = Object.fromEntries(Object.entries(ALLOWED).map(([path, [, count]]) => [path, count]));
  expect(found).toEqual(allowed);
});
