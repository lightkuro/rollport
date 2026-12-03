<script lang="ts">
    import type { Snippet } from "svelte"
    import { Tooltip } from "bits-ui"

    // An (i) beside a setting: what the setting does, in a sentence or two,
    // for whoever wants to know before choosing. It opens when pointed at,
    // when the keyboard reaches it, and when pressed, and stays while the
    // pointer is on the words. Needs a Tooltip.Provider above it.
    let {
        about,
        children,
    }: {
        /// What it explains, for a screen reader: "About hidden photos".
        about: string
        /// The explanation.
        children: Snippet
    } = $props()

    let open = $state(false)
</script>

<Tooltip.Root bind:open delayDuration={150} disableCloseOnTriggerClick>
    <!-- A 24 px target around the 16 px circle. -->
    <Tooltip.Trigger
        aria-label={about}
        onclick={() => (open = true)}
        class="group -m-1 grid size-6 shrink-0 cursor-help place-items-center rounded-full"
    >
        <span
            aria-hidden="true"
            class="grid size-4 place-items-center rounded-full border border-edge font-serif text-[11px] leading-none font-semibold text-muted italic transition-colors group-hover:border-ink group-hover:text-ink group-focus-visible:border-ink group-focus-visible:text-ink group-data-[state=delayed-open]:border-ink group-data-[state=instant-open]:border-ink"
        >
            i
        </span>
    </Tooltip.Trigger>
    <Tooltip.Portal>
        <!-- Above the Options panel (z-50), like the menus. It comes and goes
             as they do. -->
        <Tooltip.Content
            role="tooltip"
            sideOffset={6}
            collisionPadding={12}
            class="z-60 max-w-64 rounded-lg border border-line bg-canvas px-3 py-2 text-left text-xs text-pretty text-ink shadow-lg transition-[opacity,translate] duration-150 ease-out outline-none data-ending-style:translate-y-1 data-ending-style:opacity-0 data-starting-style:translate-y-1 data-starting-style:opacity-0 motion-reduce:transition-none"
        >
            {@render children()}
        </Tooltip.Content>
    </Tooltip.Portal>
</Tooltip.Root>
