<script lang="ts">
    import { untrack } from "svelte"
    import ChevronDown from "@lucide/svelte/icons/chevron-down"
    import Menu from "./Menu.svelte"
    import {
        LAYOUTS,
        ask,
        earlierSaid,
        hiddenPlace,
        lostSaid,
        sortAsk,
        sortedSaid,
        type Earlier,
        type Folder,
        type Place,
        type Roll,
        type Sorted,
    } from "../flow"

    // Where the Hidden album goes, in a folder that takes it, and the way to
    // move hidden photos there that were imported before. Drawn under Media
    // types, which is where the album is ticked.
    let {
        folder,
        roll,
        trigger,
    }: {
        folder: Extract<Folder, { folder: "known" }>
        roll: Extract<Roll, { roll: "done" }> | null
        /// The look of a row of Options.
        trigger: string
    } = $props()

    let trouble = $state("")

    /// The naming makes folders, so there is a folder to put a Hidden one in.
    const nested = $derived(folder.example.includes("/"))
    /// Year and month folders: the folder a photo is in is its month.
    const each = $derived(
        folder.layout === LAYOUTS[1]?.layout ? "month" : "folder",
    )
    /// With no folders, "inside" is the one Hidden folder (Place::Inside in
    /// state.rs), and is shown as that.
    const place = $derived<Place>(
        folder.hiddenPlace === "inside" && !nested
            ? "folder"
            : folder.hiddenPlace,
    )
    const said = $derived<Record<Place, string>>({
        with: "With the rest",
        folder: "In a Hidden folder",
        inside: `In each ${each}’s Hidden folder`,
    })
    const choices = $derived(
        (["with", "folder", "inside"] as const)
            .filter((value) => value !== "inside" || nested)
            .map((value) => ({
                value,
                label: said[value],
                detail: hiddenPlace(value, folder.example),
                mono: true,
            })),
    )

    async function choose(place: string) {
        trouble = ""
        try {
            await ask("set_hidden_place", { place: place as Place })
        } catch (reason) {
            trouble = String(reason)
        }
    }

    /// Hidden photos this folder imported before it kept them apart, as far
    /// as Rust can tell. Null when it cannot, and until it has answered.
    let earlier = $state<Earlier | null>(null)

    type Sort =
        | { state: "idle" | "asked" | "moving" }
        | { state: "moved"; sorted: Sorted }
        | { state: "refused"; reason: string }
    let sort = $state<Sort>({ state: "idle" })

    /// Everything the count goes by: the folder, its answer, and what the
    /// iPhone and the folder hold.
    const counted = $derived(
        [
            folder.path,
            folder.hiddenPlace,
            folder.lastImport,
            roll ? [roll.all.files, roll.new.files, roll.undated] : "",
        ].join("|"),
    )

    /// Only the last question's answer counts.
    let asking = 0
    function look() {
        const mine = ++asking
        ask<"hidden_earlier", Earlier | null>("hidden_earlier")
            .then((answer) => {
                if (mine === asking) earlier = answer
            })
            .catch((e) => console.error("hidden_earlier", e))
    }

    // Asked again whenever what it goes by changes. A question that was open
    // is about a count that may no longer hold, so it is put away.
    $effect(() => {
        void counted
        untrack(() => {
            if (sort.state !== "moving") sort = { state: "idle" }
            look()
        })
    })

    /// Move them. Only ever after the question was answered.
    async function move() {
        if (sort.state !== "asked") return
        sort = { state: "moving" }
        try {
            const sorted = await ask<"sort_hidden", Sorted>("sort_hidden")
            sort = { state: "moved", sorted }
        } catch (reason) {
            sort = { state: "refused", reason: String(reason) }
        }
        look()
    }

    const focus = (button: HTMLElement) => button.focus()
    const note = "px-4 pb-3 text-xs text-pretty text-muted"
    const small =
        "flex h-7 shrink-0 items-center rounded-md border border-line px-2.5 text-xs font-medium text-ink transition-colors hover:bg-subtle"
</script>

<Menu
    value={place}
    items={choices}
    onchoose={choose}
    label="Hidden album"
    title="Where photos from the Hidden album go, from the next import on. Saved with this folder."
    class={trigger}
>
    <span class="shrink-0 text-muted" aria-hidden="true">Hidden album</span>
    <span class="ml-auto flex min-w-0 items-center gap-2 font-medium">
        <span class="truncate">{said[place]}</span>
        <ChevronDown size={12} class="shrink-0 text-muted" aria-hidden="true" />
    </span>
</Menu>
{#if trouble}
    <p class="px-4 pb-3 text-xs text-pretty text-tomato-11" role="alert">
        {trouble}
    </p>
{/if}

{#if sort.state === "asked" && earlier && earlier.files > 0}
    <!-- The question, in place of the offer: what moves, where to, and what
         does not happen. -->
    <div
        class="px-4 pb-3 text-xs"
        role="group"
        aria-label="Move hidden photos imported earlier"
    >
        <p class="font-medium">{sortAsk(earlier)}</p>
        <p class="mt-1 text-pretty text-muted">
            They go where hidden photos are imported now, for example:
        </p>
        <p class="mt-1 font-mono break-all text-muted">
            {hiddenPlace(folder.hiddenPlace, folder.example)}
        </p>
        <p class="mt-1 text-pretty text-muted">
            They stay in this folder. Rollport deletes nothing, and changes
            nothing on the iPhone.
        </p>
        <div class="mt-2 flex justify-end gap-2">
            <button
                type="button"
                class={small}
                onclick={() => (sort = { state: "idle" })}
                {@attach focus}
            >
                Cancel
            </button>
            <button type="button" class={small} onclick={move}>Move</button>
        </div>
    </div>
{:else if sort.state === "moving"}
    <p class={note} aria-live="polite">Moving…</p>
{:else}
    {#if sort.state === "moved"}
        <p class={note} aria-live="polite">{sortedSaid(sort.sorted)}</p>
    {:else if sort.state === "refused"}
        <p class={note} aria-live="polite">
            Nothing was moved. {sort.reason}
        </p>
    {/if}
    {#if earlier && earlier.files > 0}
        <div class="flex items-center gap-3 px-4 pb-3 text-xs text-muted">
            <span class="text-pretty">{earlierSaid(earlier)}</span>
            <button
                type="button"
                class="{small} ml-auto"
                onclick={() => (sort = { state: "asked" })}
            >
                Move…
            </button>
        </div>
    {/if}
    {#if earlier && earlier.lost > 0}
        <p class={note}>{lostSaid(earlier)}</p>
    {/if}
{/if}
