// Command s2verify is a throwaway S2 verification harness: it lists local
// containers and runs no-pull detection, printing the results. Deleted after S2.
package main

import (
	"context"
	"fmt"
	"os"

	"github.com/xxllllll/dockerdog/internal/engine"
)

func main() {
	w := engine.NewLocalWorker()
	ctx := context.Background()

	views, err := w.List(ctx)
	if err != nil {
		fmt.Fprintln(os.Stderr, "List error:", err)
		os.Exit(1)
	}
	fmt.Printf("=== List: %d containers ===\n", len(views))
	for _, v := range views {
		fmt.Printf("  %-30s img=%s:%s running=%v label=%v digest=%.20s\n",
			v.Name, v.ImageName, v.ImageTag, v.Running, v.LabelEnabled, v.CurrentDigest)
	}

	results, err := w.Detect(ctx, nil)
	if err != nil {
		fmt.Fprintln(os.Stderr, "Detect error:", err)
		os.Exit(1)
	}
	fmt.Printf("=== Detect: %d results ===\n", len(results))
	for _, r := range results {
		status := "up-to-date"
		if r.UpdateAvailable {
			status = "UPDATE AVAILABLE"
		}
		if r.Error != "" {
			status = "FAILED: " + r.Error
		}
		fmt.Printf("  %-30s %s\n", r.Name, status)
	}
}
