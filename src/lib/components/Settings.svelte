<script lang="ts">
    import { untrack } from "svelte"
    import { getVersion } from "@tauri-apps/api/app"
    import { invoke } from "@tauri-apps/api/core"
    import { Tabs, Tooltip } from "bits-ui"
    import Check from "@lucide/svelte/icons/check"
    import ChevronDown from "@lucide/svelte/icons/chevron-down"
    import ChevronLeft from "@lucide/svelte/icons/chevron-left"
    import Info from "$lib/components/Info.svelte"
    import Menu from "$lib/components/Menu.svelte"
    import {
        HIDDEN_FOLDER,
        LAYOUTS,
        count,
        earlierSaid,
        hiddenPlace,
        lostSaid,
        newer,
        sortAsk,
        sortedSaid,
        tell,
        type Earlier,
        type Folder,
        type Hidden,
        type Roll,
        type Sorted,
    } from "$lib/flow"

    // The Settings, reached from the Options: what is decided once and left
    // alone, where the Options are what an import is asked each time. Each
    // has an (i) that says what it does. A second tab, Advanced, is there
    // only for whoever asks for it.
    let {
        folder,
        roll,
        advanced,
        onback,
    }: {
        folder: Extract<Folder, { folder: "known" }>
        /// The iPhone's camera roll once it is read: how many of the new
        /// photos are hidden.
        roll: Extract<Roll, { roll: "done" }> | null
        /// The Advanced tab is shown.
        advanced: boolean
        /// Back to the Options.
        onback: () => void
    } = $props()

    let tab = $state("general")

    // The tab goes with its checkbox, and takes whoever is on it along.
    $effect(() => {
        if (!advanced) tab = "general"
    })

    /// What Rust says that no folder or phone decides (About in lib.rs).
    let facts = $state<{ commandLine: string; newest: string }>()
    invoke<{ commandLine: string; newest: string }>("about")
        .then((answer) => (facts = answer))
        .catch((e) => console.error("about", e))

    let version = $state("")
    getVersion()
        .then((answer) => (version = answer))
        .catch(() => {})

    // --- Hidden photos

    /// The naming makes folders, so there is a folder to put a Hidden one in.
    const nested = $derived(folder.example.includes("/"))

    /// Year and month folders: the folder a photo is in is its month.
    const monthly = $derived(folder.layout === LAYOUTS[1]?.layout)

    /// With no folders, "inside each" is the one Hidden folder (Hidden::Inside
    /// in state.rs), and is shown as that.
    const hidden = $derived<Hidden>(
        folder.hidden === "inside" && !nested ? "folder" : folder.hidden,
    )

    const SAID = $derived<Record<Hidden, string>>({
        include: "Like any other",
        skip: "Left on the iPhone",
        folder: `${HIDDEN_FOLDER} folder`,
        inside: monthly
            ? `${HIDDEN_FOLDER} folder per month`
            : `${HIDDEN_FOLDER} folder per folder`,
    })

    const choices = $derived([
        {
            value: "include",
            label: "Import like any other",
            detail: "With the rest, as Rollport always has",
        },
        {
            value: "skip",
            label: "Leave on the iPhone",
            detail: "Hidden photos are not imported",
        },
        {
            value: "folder",
            label: `Into a ${HIDDEN_FOLDER} folder`,
            detail: hiddenPlace("folder", folder.example),
            mono: true,
        },
        ...(nested
            ? [
                  {
                      value: "inside",
                      label: monthly
                          ? `Into a ${HIDDEN_FOLDER} folder in each month`
                          : `Into a ${HIDDEN_FOLDER} folder in each folder`,
                      detail: hiddenPlace("inside", folder.example),
                      mono: true,
                  },
              ]
            : []),
    ])

    /// How many of the new photos the answer is about, once that is known.
    const found = $derived.by(() => {
        if (!roll) return ""
        if (roll.undated)
            return `Rollport could not read which photos are hidden on this iPhone.${
                folder.hidden === "include"
                    ? ""
                    : " Nothing is imported until it can."
            }`
        if (roll.hidden === 0)
            return "No new photo or video on this iPhone is hidden."
        return roll.hidden === 1
            ? "1 new photo or video on this iPhone is hidden."
            : `${count(roll.hidden)} new photos and videos on this iPhone are hidden.`
    })

    // --- Hidden photos imported earlier

    /// Hidden photos this folder imported before it kept them apart, as far
    /// as Rust can tell: with the iPhone read and a folder that has a place
    /// for them. Null when it cannot, and until it has answered.
    let earlier = $state<Earlier | null>(null)

    type Sort =
        | { state: "idle" | "asked" | "moving" }
        | { state: "moved"; sorted: Sorted }
        | { state: "refused"; reason: string }

    let sort = $state<Sort>({ state: "idle" })

    /// Everything the count goes by: the folder, its answer, and what the
    /// iPhone and the folder hold. Not the flow itself, which arrives several
    /// times a second while a copy runs.
    const counted = $derived(
        [
            folder.path,
            folder.hidden,
            roll ? [roll.all.files, roll.new.files, roll.undated] : "",
        ].join("|"),
    )

    /// Only the last question's answer counts.
    let asking = 0

    function look() {
        const mine = ++asking
        invoke<Earlier | null>("hidden_earlier")
            .then((answer) => {
                if (mine === asking) earlier = answer
            })
            .catch((e) => console.error("hidden_earlier", e))
    }

    // Asked again whenever what it goes by changes. A question that was
    // open is about a count that may no longer hold, so it is put away.
    $effect(() => {
        void counted
        untrack(() => {
            if (sort.state === "asked") sort = { state: "idle" }
            look()
        })
    })

    /// Move them. Only ever after the question was answered.
    async function move() {
        if (sort.state !== "asked") return
        sort = { state: "moving" }

        try {
            sort = {
                state: "moved",
                sorted: await invoke<Sorted>("sort_hidden"),
            }
        } catch (e) {
            sort = {
                state: "refused",
                reason: typeof e === "string" ? e : "the files would not move",
            }
        }

        look()
    }

    // --- Updates

    type Update =
        | { state: "idle" | "checking" | "newest" | "none" | "failed" }
        | { state: "newer"; version: string }

    let update = $state<Update>({ state: "idle" })

    /// Ask which release is the newest. Only ever when the button is pressed:
    /// Rollport does not go online by itself. The answer is a public page,
    /// and only its version number is used: digits and dots, or it is no
    /// answer.
    async function check() {
        if (!facts?.newest || update.state === "checking") return
        update = { state: "checking" }

        try {
            const answer = await fetch(facts.newest, { cache: "no-store" })

            // The repository has no release yet.
            if (answer.status === 404) {
                update = { state: "none" }
                return
            }
            if (!answer.ok) throw new Error(`status ${answer.status}`)

            const release: unknown = await answer.json()
            const tag =
                typeof release === "object" &&
                release !== null &&
                "tag_name" in release
                    ? String(release.tag_name).replace(/^v/, "")
                    : ""

            if (!/^\d+(\.\d+){0,3}$/.test(tag)) throw new Error("no version")

            update = newer(tag, version)
                ? { state: "newer", version: tag }
                : { state: "newest" }
        } catch (e) {
            console.error("check for updates", e)
            update = { state: "failed" }
        }
    }

    // --- The command line

    let copied = $state(false)

    function copy() {
        if (!facts) return
        navigator.clipboard
            .writeText(facts.commandLine)
            .then(() => {
                copied = true
                setTimeout(() => (copied = false), 2000)
            })
            .catch((e) => console.error("copy the command", e))
    }

    /// The back button takes the focus as the panel opens, so the keyboard
    /// starts where the pointer would.
    function first(button: HTMLElement) {
        button.focus()
    }

    const row = "flex h-10 items-center gap-2 px-4"
    const note = "px-4 pb-3 text-xs text-pretty text-muted"
    // A small button on the row's right, frosted like the others.
    const small =
        "glass btn-glass flex h-7 shrink-0 items-center rounded-lg px-3 font-medium disabled:opacity-50"
    const pick =
        "ml-auto flex h-7 min-w-0 items-center gap-2 rounded-md pr-1 pl-2 font-medium transition-colors hover:bg-subtle focus-visible:bg-subtle data-[state=open]:bg-subtle"
    const tabLook =
        "h-7 rounded-md px-3 font-medium text-muted transition-colors hover:text-ink data-[state=active]:bg-element data-[state=active]:text-ink"
    const code = "font-mono whitespace-nowrap"
</script>

<Tooltip.Provider delayDuration={150}>
    <!-- The way back, and where this is. The title is centred on the panel,
         whatever the back button measures. -->
    <div class="relative flex h-10 items-center border-b border-line px-2">
        <button
            type="button"
            onclick={onback}
            {@attach first}
            class="relative z-10 flex h-7 items-center gap-1 rounded-md pr-2 pl-1 font-medium text-muted -outline-offset-2! transition-colors hover:bg-subtle hover:text-ink"
        >
            <ChevronLeft size={14} aria-hidden="true" />
            Options
        </button>
        <h2
            class="pointer-events-none absolute inset-x-0 text-center font-semibold"
        >
            Settings
        </h2>
    </div>

    <Tabs.Root bind:value={tab}>
        {#if advanced}
            <Tabs.List class="flex gap-1 border-b border-line px-3 py-2">
                <Tabs.Trigger value="general" class={tabLook}>
                    General
                </Tabs.Trigger>
                <Tabs.Trigger value="advanced" class={tabLook}>
                    Advanced
                </Tabs.Trigger>
            </Tabs.List>
        {/if}

        <Tabs.Content value="general" class="divide-y divide-line outline-none">
            <div>
                <div class={row}>
                    <span class="shrink-0 text-muted">Hidden photos</span>
                    <Info about="About hidden photos">
                        Photos and videos in the Hidden album of the iPhone’s
                        Photos app. Rollport has always imported them like any
                        other. You can leave them on the iPhone, or have them
                        put in a folder named {HIDDEN_FOLDER}. This is for
                        imports from now on. Hidden photos imported earlier stay
                        where they are, unless you have them moved: Rollport
                        offers that here when the iPhone is connected and it
                        finds some. Saved with this folder, and a new folder
                        starts with the same choice.
                    </Info>
                    <Menu
                        value={hidden}
                        items={choices}
                        onchoose={(hidden) => tell("set_hidden", { hidden })}
                        label="Hidden photos, saved with this folder"
                        class={pick}
                    >
                        <span class="truncate">{SAID[hidden]}</span>
                        <ChevronDown
                            size={12}
                            class="shrink-0 text-muted"
                            aria-hidden="true"
                        />
                    </Menu>
                </div>
                {#if found}
                    <p class={note}>{found}</p>
                {/if}

                {#if sort.state === "asked" && earlier && earlier.files > 0}
                    <!-- The question, in place of the offer: what moves,
                         where to, and what does not happen. -->
                    <div
                        class="px-4 pb-3 text-xs"
                        role="group"
                        aria-label="Move hidden photos imported earlier"
                    >
                        <p class="font-medium">{sortAsk(earlier)}</p>
                        <p class="mt-1 text-pretty text-muted">
                            They go where hidden photos are imported now, for
                            example:
                        </p>
                        <p class="mt-1 font-mono break-all text-muted">
                            {hiddenPlace(folder.hidden, folder.example)}
                        </p>
                        <p class="mt-1 text-pretty text-muted">
                            They stay in this folder. Nothing is deleted, and
                            nothing changes on the iPhone.
                        </p>
                        <div class="mt-2 flex justify-end gap-2">
                            <button
                                type="button"
                                onclick={() => (sort = { state: "idle" })}
                                {@attach first}
                                class={small}
                            >
                                Cancel
                            </button>
                            <button type="button" onclick={move} class={small}>
                                Move
                            </button>
                        </div>
                    </div>
                {:else if sort.state === "moving"}
                    <p class={note} aria-live="polite">Moving…</p>
                {:else}
                    {#if sort.state === "moved"}
                        <p class={note} aria-live="polite">
                            {sortedSaid(sort.sorted)}
                        </p>
                    {:else if sort.state === "refused"}
                        <p class={note} aria-live="polite">
                            Nothing was moved: {sort.reason}
                        </p>
                    {/if}
                    {#if earlier && earlier.files > 0}
                        <div
                            class="flex items-center gap-3 px-4 pb-3 text-xs text-muted"
                        >
                            <span class="text-pretty">
                                {earlierSaid(earlier)}
                            </span>
                            <button
                                type="button"
                                onclick={() => (sort = { state: "asked" })}
                                class="{small} ml-auto text-ink"
                            >
                                Move…
                            </button>
                        </div>
                    {/if}
                    {#if earlier && earlier.lost > 0}
                        <p class={note}>{lostSaid(earlier)}</p>
                    {/if}
                {/if}
            </div>

            <div>
                <div class={row}>
                    <span class="shrink-0 text-muted">Updates</span>
                    <Info about="About updates">
                        Rollport never goes online by itself. Check for updates
                        asks GitHub which version is the newest, and sends
                        nothing about you or your photos. A newer version is
                        yours to download and install.
                    </Info>
                    <button
                        type="button"
                        onclick={check}
                        disabled={!facts?.newest || update.state === "checking"}
                        class="{small} ml-auto"
                    >
                        Check for updates
                    </button>
                </div>
                <p class="{note} flex items-center gap-2" aria-live="polite">
                    {#if update.state === "checking"}
                        Asking GitHub…
                    {:else if update.state === "newest"}
                        {version ? `Rollport ${version}` : "This"} is the newest version.
                    {:else if update.state === "newer"}
                        <span>
                            Version {update.version} is out.
                            {version ? `This is ${version}.` : ""}
                        </span>
                        <button
                            type="button"
                            onclick={() =>
                                tell("show_help", { page: "releases" })}
                            class="rounded px-1 font-medium text-ink underline decoration-faint underline-offset-2 transition-colors hover:decoration-current"
                        >
                            Download
                        </button>
                    {:else if update.state === "none"}
                        No version has been published to check against yet.
                    {:else if update.state === "failed"}
                        Could not check. Is this computer online?
                    {:else if version}
                        This is Rollport {version}.
                    {:else}
                        <!-- Its room, kept until the version is known. -->
                        &nbsp;
                    {/if}
                </p>
            </div>

            <div class={row}>
                <label class="flex min-w-0 items-center gap-3">
                    <input
                        type="checkbox"
                        checked={advanced}
                        onchange={(event) =>
                            tell("set_advanced", {
                                advanced: event.currentTarget.checked,
                            })}
                        class="peer sr-only"
                    />
                    <!-- Drawn as the boxes in Media types are. -->
                    <span
                        aria-hidden="true"
                        class={[
                            "flex size-4 shrink-0 items-center justify-center rounded-sm border peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-ink/55",
                            advanced
                                ? "border-ink bg-ink text-canvas"
                                : "border-edge",
                        ]}
                    >
                        {#if advanced}
                            <Check size={12} strokeWidth={3} />
                        {/if}
                    </span>
                    <span class="truncate">Show advanced settings</span>
                </label>
                <Info about="About advanced settings">
                    Adds an Advanced tab, for things most people never need: for
                    now, importing from the command line.
                </Info>
            </div>
        </Tabs.Content>

        <Tabs.Content value="advanced" class="outline-none">
            <div class="{row} pt-1">
                <span class="shrink-0 text-muted">Command line</span>
                <Info about="About the command line">
                    For a terminal, a script or a scheduled task. The command
                    waits for the iPhone, imports what is new into its folder
                    with that folder’s settings, and ends without opening this
                    window. It ends with 0 when everything was imported, 1 when
                    something was not, and 2 when there was no iPhone or no
                    folder.
                </Info>
                <button
                    type="button"
                    onclick={copy}
                    disabled={!facts}
                    class="{small} ml-auto"
                >
                    {copied ? "Copied" : "Copy"}
                </button>
            </div>
            <div class="px-4 pb-3">
                <code
                    class="block cursor-text rounded-md border border-line bg-subtle px-2 py-2 font-mono text-xs break-all select-text"
                >
                    {facts?.commandLine ?? "…"}
                </code>
                <p class="mt-2 text-xs text-pretty text-muted">
                    Imports what is new without opening the window. Add
                    <span class={code}>--to</span> and a folder to import
                    somewhere else, or <span class={code}>--help</span> to see everything
                    it takes.
                </p>
            </div>
        </Tabs.Content>
    </Tabs.Root>
</Tooltip.Provider>
