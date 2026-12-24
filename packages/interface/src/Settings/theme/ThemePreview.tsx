import { Drive, Document, Folder, Laptop } from "@wingdrive/assets/icons";
import {
  Check,
  CheckCircle,
  ClockCounterClockwise,
  GridFour,
  House,
  Info,
  ListBullets,
  MagnifyingGlass,
  Star,
  Warning,
  XCircle,
} from "@phosphor-icons/react";
import clsx from "clsx";
import { createContext, useContext, useMemo, type CSSProperties, type ReactNode } from "react";
import { ThemedIcon } from "../../components/ThemedIcon";
import { ThemePreviewContext } from "../../hooks/useTheme";
import { useTranslation } from "../../i18n";
import { themePreviewClass, themeStyle } from "../../theme/apply";
import type { IconColors } from "../../theme/iconTint";
import type { ThemeColors, ThemeToken } from "../../theme/tokens";

interface Selection {
  active: ThemeToken | null;
  onPick: (token: ThemeToken) => void;
}

const SelectionContext = createContext<Selection>({ active: null, onPick: () => {} });

/**
 * One element of the preview and the colors it draws, the most visible first. It gets a ring while one of them
 * is being edited, and a click on it starts editing the first.
 */
function Part({
  tokens,
  className,
  children,
  style,
}: {
  tokens: readonly [ThemeToken, ...ThemeToken[]];
  className?: string;
  children?: ReactNode;
  style?: CSSProperties;
}) {
  const { active, onPick } = useContext(SelectionContext);
  return (
    // The pointer is a shortcut here: the list of colors does the same by keyboard
    <div
      data-tokens={tokens.join(" ")}
      style={style}
      onClick={(event) => {
        event.stopPropagation();
        onPick(tokens[0]);
      }}
      className={clsx(
        "cursor-pointer",
        active && tokens.includes(active) && "outline-2 outline-offset-1 outline-dashed outline-accent-faint",
        className
      )}
    >
      {children}
    </div>
  );
}

function Panel({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="space-y-2">
      <h4 className="text-xs font-semibold text-ink-dull">{title}</h4>
      {children}
    </section>
  );
}

const SURFACES = ["app-box", "app-dark-box", "app-darker-box", "app-light-box"] as const;

/** Draws every element of the interface in the colors being edited, without touching the rest of the window. */
export function ThemePreview({
  colors,
  base,
  active,
  onPick,
}: {
  colors: ThemeColors;
  base: "dark" | "light";
  active: ThemeToken | null;
  onPick: (token: ThemeToken) => void;
}) {
  const { t } = useTranslation("settings", { keyPrefix: "appearance.preview" });
  const selection = useMemo(() => ({ active, onPick }), [active, onPick]);
  const themed = useMemo(() => ({ isDark: base === "dark", icons: colors as Partial<IconColors> }), [base, colors]);
  const files = [
    { icon: Folder, token: "icon-folder", name: t("folder") },
    { icon: Document, token: "icon-file", name: t("file") },
    { icon: Drive, token: "icon-device", name: t("drive") },
    { icon: Laptop, token: "icon-device", name: t("computer") },
  ] as const;
  const status = [
    { token: "status-success", icon: CheckCircle, text: t("success") },
    { token: "status-warning", icon: Warning, text: t("warning") },
    { token: "status-error", icon: XCircle, text: t("error") },
    { token: "status-info", icon: Info, text: t("info") },
  ] as const;

  return (
    <SelectionContext.Provider value={selection}>
      <ThemePreviewContext.Provider value={themed}>
        <div
          role="img"
          aria-label={t("label")}
          className={clsx(
            themePreviewClass(base),
            "select-none overflow-hidden rounded-lg border border-app-line bg-app text-sm text-ink"
          )}
          style={themeStyle(colors)}
        >
          <div className="flex min-h-64">
            <Part tokens={["sidebar", "sidebar-line"]} className="w-40 shrink-0 space-y-1 border-r border-sidebar-line bg-sidebar p-2">
              <Part tokens={["sidebar-box", "sidebar-line", "sidebar-ink", "sidebar-shade"]} className="mb-2 truncate rounded-md border border-sidebar-line bg-sidebar-box px-2 py-1 text-xs text-sidebar-ink shadow-sm shadow-sidebar-shade/40">
                {t("library")}
              </Part>
              <Part tokens={["sidebar-selected", "sidebar-ink", "symbol-active"]} className="flex items-center gap-2 rounded-md bg-sidebar-selected px-2 py-1 text-xs text-sidebar-ink">
                <House className="size-3.5 shrink-0 text-symbol-active" weight="fill" />
                <span className="truncate">{t("selected")}</span>
              </Part>
              {[ClockCounterClockwise, Star].map((Symbol, index) => (
                <Part key={index} tokens={["sidebar-ink-dull"]} className="flex items-center gap-2 rounded-md px-2 py-1 text-xs text-sidebar-ink-dull">
                  <Part tokens={["sidebar-symbol"]} className="shrink-0">
                    <Symbol className="size-3.5 text-sidebar-symbol" />
                  </Part>
                  <span className="truncate">{index ? t("favorites") : t("recents")}</span>
                </Part>
              ))}
              <Part tokens={["sidebar-divider"]} className="!my-2 h-px bg-sidebar-divider" />
              <Part tokens={["sidebar-ink-faint"]} className="px-2 text-xs text-sidebar-ink-faint">
                {t("heading")}
              </Part>
              <Part tokens={["sidebar-button", "sidebar-ink"]} className="rounded-md bg-sidebar-button px-2 py-1 text-center text-xs text-sidebar-ink">
                {t("button")}
              </Part>
            </Part>

            <div className="flex min-w-0 flex-1 flex-col">
              <Part tokens={["app-line", "symbol"]} className="flex items-center gap-2 border-b border-app-line px-3 py-2">
                <GridFour className="size-4 text-symbol-active" weight="fill" />
                <ListBullets className="size-4 text-symbol" />
                <Part tokens={["app-input", "app-line", "ink-faint"]} className="ml-auto flex w-32 items-center gap-1 rounded-md border border-app-line bg-app-input px-2 py-0.5 text-xs text-ink-faint">
                  <MagnifyingGlass className="size-3 text-symbol" />
                  {t("search")}
                </Part>
              </Part>
              <Part tokens={["app", "ink"]} className="flex-1 space-y-3 p-3">
                <div className="grid grid-cols-4 gap-2">
                  {files.map(({ icon, token, name }, index) => (
                    <Part
                      key={name}
                      tokens={index ? [token] : [token, "app-selected-item"]}
                      className={clsx("min-w-0 rounded-md p-1.5 text-center", !index && "bg-app-selected-item")}
                    >
                      <ThemedIcon src={icon} alt="" className="mx-auto size-10" />
                      <span className="mt-1 block truncate text-xs">{name}</span>
                    </Part>
                  ))}
                </div>
                <div className="text-xs">
                  <Part tokens={["app-hover", "ink-dull"]} className="flex justify-between rounded-md bg-app-hover px-2 py-1">
                    <span>{t("rowHover")}</span>
                    <span className="text-ink-dull">24 KB</span>
                  </Part>
                  <Part tokens={["app-selected", "ink"]} className="mt-1 flex justify-between rounded-md bg-app-selected px-2 py-1">
                    <span>{t("rowSelected")}</span>
                    <span className="text-ink-dull">1.2 MB</span>
                  </Part>
                  <Part tokens={["app-active", "ink"]} className="mt-1 rounded-md bg-app-active px-2 py-1">
                    {t("rowPressed")}
                  </Part>
                </div>
              </Part>
            </div>
            <Part tokens={["app-explorer-scrollbar"]} className="flex w-2.5 justify-center py-2">
              <div className="h-16 w-1.5 rounded-full bg-app-explorer-scrollbar" />
            </Part>
          </div>

          <Part tokens={["app-divider"]} className="h-px bg-app-divider" />

          <div className="grid gap-4 p-3 sm:grid-cols-2">
            <Panel title={t("text")}>
              <Part tokens={["ink"]}>{t("main")}</Part>
              <Part tokens={["ink-dull"]} className="text-ink-dull">{t("secondary")}</Part>
              <Part tokens={["ink-faint"]} className="text-ink-faint">{t("hint")}</Part>
              <Part tokens={["link"]} className="text-link underline">{t("link")}</Part>
            </Panel>

            <Panel title={t("buttons")}>
              <div className="flex flex-wrap gap-2 text-xs font-medium">
                <Part tokens={["accent", "accent-ink"]} className="rounded-md bg-accent px-3 py-1.5 text-accent-ink">{t("primary")}</Part>
                <Part tokens={["accent-faint", "accent-ink"]} className="rounded-md bg-accent-faint px-3 py-1.5 text-accent-ink">{t("hover")}</Part>
                <Part tokens={["accent-deep", "accent-ink"]} className="rounded-md bg-accent-deep px-3 py-1.5 text-accent-ink">{t("pressed")}</Part>
                <Part tokens={["accent-ink"]} className="flex size-7 items-center justify-center rounded-md bg-accent text-accent-ink">
                  <Check weight="bold" />
                </Part>
                <Part tokens={["app-button", "app-line"]} className="rounded-md border border-app-line bg-app-button px-3 py-1.5">{t("secondaryButton")}</Part>
              </div>
              <Part tokens={["app-focus", "accent"]} className="rounded-md bg-app-focus px-2 py-1 text-xs ring-2 ring-accent">{t("focused")}</Part>
              <Part tokens={["app-slider", "accent"]} className="h-2 overflow-hidden rounded-full bg-app-slider">
                <div className="h-full w-2/3 bg-accent" />
              </Part>
            </Panel>

            <Panel title={t("menu")}>
              <Part tokens={["menu", "menu-line", "menu-shade"]} className="rounded-md border border-menu-line bg-menu p-1 text-xs shadow-lg shadow-menu-shade/30">
                <Part tokens={["menu-ink"]} className="px-2 py-1 text-menu-ink">{t("menuItem")}</Part>
                <Part tokens={["menu-hover", "menu-ink"]} className="rounded bg-menu-hover px-2 py-1 text-menu-ink">{t("menuHover")}</Part>
                <Part tokens={["menu-selected", "menu-ink"]} className="mt-0.5 rounded bg-menu-selected px-2 py-1 text-menu-ink">{t("menuSelected")}</Part>
                <Part tokens={["menu-line"]} className="my-1 h-px bg-menu-line" />
                <Part tokens={["menu-faint"]} className="px-2 py-1 text-menu-faint">Ctrl+C</Part>
              </Part>
            </Panel>

            <Panel title={t("status")}>
              {status.map(({ token, icon: Symbol, text }) => (
                <Part key={token} tokens={[token]} className="flex items-center gap-2 rounded-md px-1 text-xs" style={{ color: `var(--color-${token})` }}>
                  <Symbol weight="fill" className="size-4 shrink-0" />
                  {text}
                </Part>
              ))}
            </Panel>

            <Panel title={t("surfaces")}>
              <div className="grid grid-cols-4 gap-2">
                {SURFACES.map((token) => (
                  <Part key={token} tokens={[token, "app-line"]} className="h-9 rounded-md border border-app-line" style={{ background: `var(--color-${token})` }} />
                ))}
              </div>
            </Panel>

            <Panel title={t("dialog")}>
              <Part tokens={["app-overlay", "app-frame", "app-shade"]} className="rounded-lg border border-app-frame bg-app-overlay p-3 text-xs shadow-lg shadow-app-shade/40">
                <p className="font-medium">{t("dialogTitle")}</p>
                <p className="mt-1 text-ink-dull">{t("dialogText")}</p>
              </Part>
            </Panel>
          </div>
        </div>
      </ThemePreviewContext.Provider>
    </SelectionContext.Provider>
  );
}
