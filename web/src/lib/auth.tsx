import { createContext, useCallback, useContext, useEffect, useMemo, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api, onUnauthorized } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import type { AuthMode } from "@/types/api";

interface AuthContextValue {
  loading: boolean;
  authenticated: boolean;
  authMode: AuthMode;
  login: (password: string) => Promise<void>;
  logout: () => Promise<void>;
  refreshAuth: () => Promise<void>;
}

const AuthContext = createContext<AuthContextValue | null>(null);

export function AuthProvider({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient();

  const meQuery = useQuery({
    queryKey: queryKeys.authMe,
    queryFn: async () => {
      try {
        return await api.getAuthMe();
      } catch {
        return { authenticated: false, authMode: "password" as AuthMode };
      }
    },
    staleTime: 60_000,
    retry: false,
  });

  // 订阅全局 401 事件：自动清空登录态与业务缓存
  useEffect(() => {
    return onUnauthorized(() => {
      const current = queryClient.getQueryData<{ authenticated: boolean; authMode: AuthMode }>(
        queryKeys.authMe,
      );
      queryClient.setQueryData(queryKeys.authMe, {
        authenticated: false,
        authMode: current?.authMode ?? "password",
      });
      queryClient.removeQueries({
        predicate: (q) => q.queryKey[0] !== "auth",
      });
    });
  }, [queryClient]);

  const login = useCallback(
    async (password: string) => {
      await api.login(password);
      await queryClient.invalidateQueries({ queryKey: queryKeys.authMe });
      await queryClient.refetchQueries({ queryKey: queryKeys.authMe });
    },
    [queryClient],
  );

  const logout = useCallback(async () => {
    try {
      await api.logout();
    } finally {
      queryClient.setQueryData(queryKeys.authMe, {
        authenticated: false,
        authMode: "password" as AuthMode,
      });
      queryClient.removeQueries({
        predicate: (q) => q.queryKey[0] !== "auth",
      });
    }
  }, [queryClient]);

  const refreshAuth = useCallback(async () => {
    await queryClient.refetchQueries({ queryKey: queryKeys.authMe });
  }, [queryClient]);

  const authMode: AuthMode = meQuery.data?.authMode ?? "password";
  const authenticated = Boolean(meQuery.data?.authenticated);

  const value = useMemo(
    () => ({
      loading: meQuery.isPending,
      authenticated,
      authMode,
      login,
      logout,
      refreshAuth,
    }),
    [meQuery.isPending, authenticated, authMode, login, logout, refreshAuth],
  );

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>;
}

export function useAuth(): AuthContextValue {
  const ctx = useContext(AuthContext);
  if (!ctx) throw new Error("useAuth 必须在 AuthProvider 内部使用");
  return ctx;
}
