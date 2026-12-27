import { createContext, useContext, type ComponentPropsWithoutRef, type ReactNode } from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { AnimatePresence, motion } from "motion/react";
import { X } from "lucide-react";
import { EASE_SWISS, HairlineShimmer, SPRING_OVERLAY } from "@/components/ui/motion";
import { cn } from "@/lib/utils";

const DrawerOpenContext = createContext(false);

export function Drawer({
  open = false,
  children,
  ...props
}: ComponentPropsWithoutRef<typeof DialogPrimitive.Root>) {
  return (
    <DrawerOpenContext.Provider value={open}>
      <DialogPrimitive.Root open={open} {...props}>
        {children}
      </DialogPrimitive.Root>
    </DrawerOpenContext.Provider>
  );
}

export function DrawerContent({
  className,
  title,
  description,
  headerExtra,
  busy = false,
  children,
  ...props
}: Omit<ComponentPropsWithoutRef<typeof DialogPrimitive.Content>, "title"> & {
  title: ReactNode;
  description?: ReactNode;
  headerExtra?: ReactNode;
  busy?: boolean;
}) {
  const open = useContext(DrawerOpenContext);

  return (
    <AnimatePresence>
      {open && (
        <DialogPrimitive.Portal key="drawer-portal" forceMount>
          <DialogPrimitive.Overlay asChild forceMount>
            <motion.div
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0, pointerEvents: "none", transition: { duration: 0.16 } }}
              transition={{ duration: 0.18 }}
              className={cn(
                "fixed inset-0 z-50 bg-black/24 backdrop-blur-[2px] dark:bg-black/55",
                !open && "pointer-events-none",
              )}
            />
          </DialogPrimitive.Overlay>

          <DialogPrimitive.Content asChild forceMount {...props}>
            <motion.div
              initial={{ x: "100%" }}
              animate={{ x: 0 }}
              exit={{
                x: "100%",
                pointerEvents: "none",
                transition: { duration: 0.18, ease: EASE_SWISS },
              }}
              transition={SPRING_OVERLAY}
              className={cn(
                "fixed inset-y-0 right-0 z-50 flex w-full max-w-[480px] flex-col border-l border-border bg-surface text-surface-foreground shadow-float focus:outline-none",
                !open && "pointer-events-none",
                className,
              )}
            >
              <HairlineShimmer active={busy} />
              <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-4">
                <div className="min-w-0 space-y-1">
                  <DialogPrimitive.Title className="truncate text-base font-semibold tracking-tight text-foreground">
                    {title}
                  </DialogPrimitive.Title>
                  {description && (
                    <DialogPrimitive.Description className="truncate font-mono text-xs text-muted-foreground">
                      {description}
                    </DialogPrimitive.Description>
                  )}
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  {headerExtra}
                  <DialogPrimitive.Close
                    aria-label="关闭抽屉"
                    className="inline-flex h-8 w-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-surface-hover hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <X className="h-4 w-4" aria-hidden="true" />
                  </DialogPrimitive.Close>
                </div>
              </div>
              <div className="flex-1 overflow-y-auto px-5 py-4">{children}</div>
            </motion.div>
          </DialogPrimitive.Content>
        </DialogPrimitive.Portal>
      )}
    </AnimatePresence>
  );
}
