import { LocalizedText as Text } from "../i18n/LocalizedText";
import { useState } from "react";
import { View, Platform, FlatList, Pressable, ActivityIndicator } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useRouter } from "expo-router";
import { QueryError } from "../components/QueryError";
import { GlassButton } from "../components/GlassButton";
import { ProgressBar } from "../components/primitive";
import { useJobs, type ExtendedJobListItem } from "../hooks/useJobs";
import { X } from "phosphor-react-native";
import { filterJobs, formatTimeAgo, getJobDisplayName, getJobSubtext, getJobTarget, sortJobs, type JobFilter } from "../components/jobLogic";
import { useTranslation } from "react-i18next";
import { useColors } from "../theme/AppTheme";

interface JobCardProps {
	job: ExtendedJobListItem;
	onPause: (jobId: string) => Promise<void>;
	onResume: (jobId: string) => Promise<void>;
	onCancel: (jobId: string) => Promise<void>;
}

function JobCard({ job, onPause, onResume, onCancel }: JobCardProps) {
	const { t } = useTranslation("common");
	const isRunning = job.status === "running";
	const isPaused = job.status === "paused";
	const isCompleted = job.status === "completed";
	const isFailed = job.status === "failed";
	const canControl = isRunning || isPaused;
	const target = getJobTarget(job);

	const statusColor = isRunning
		? "text-link"
		: isPaused
		? "text-status-warning"
		: isCompleted
		? "text-status-success"
		: isFailed
		? "text-status-error"
		: "text-ink-dull";

	return (
		<View className="bg-app-box border border-app-line rounded-xl p-4 mb-3">
			<View className="flex-row items-start justify-between mb-2">
				<View className="flex-1 mr-3">
					<Text className="text-ink text-base font-semibold" numberOfLines={1}>
						{getJobDisplayName(job)}
					</Text>
					{target && (
						<Text className="text-ink text-sm mt-0.5" numberOfLines={1}>
							{target}
						</Text>
					)}
					<Text className="text-ink-dull text-sm mt-1" numberOfLines={isFailed ? undefined : 2}>
						{getJobSubtext(job, t("items"))}
					</Text>
				</View>

				<View className="items-end">
					<Text className={`text-xs font-medium capitalize ${statusColor}`}>
						{job.status}
					</Text>
					{job.started_at && (
						<Text className="text-ink-faint text-xs mt-1">
							{isCompleted || isFailed
								? job.completed_at
									? formatTimeAgo(new Date(job.completed_at), t)
									: formatTimeAgo(new Date(job.started_at), t)
								: formatTimeAgo(new Date(job.started_at), t)}
						</Text>
					)}
				</View>
			</View>

			{/* Progress Bar */}
			{job.progress !== null && job.progress !== undefined && (isRunning || isPaused) && (
				<View className="mb-3">
					<ProgressBar
						fraction={job.progress}
						label={t(getJobDisplayName(job))}
						className={isPaused ? "bg-status-warning" : undefined}
					/>
				</View>
			)}

			{/* Controls */}
			{canControl && (
				<View className="flex-row gap-2 mt-1">
					{isRunning && (
						<Pressable
							accessibilityRole="button"
							onPress={() => onPause(job.id)}
							className="bg-app-dark-box rounded-lg px-4 py-2 flex-1"
						>
							<Text className="text-ink-dull text-sm font-medium text-center">
								Pause
							</Text>
						</Pressable>
					)}
					{isPaused && (
						<Pressable
							accessibilityRole="button"
							onPress={() => onResume(job.id)}
							className="bg-accent/20 rounded-lg px-4 py-2 flex-1"
						>
							<Text className="text-link text-sm font-medium text-center">
								Resume
							</Text>
						</Pressable>
					)}
					<Pressable
						accessibilityRole="button"
						onPress={() => onCancel(job.id)}
						className="bg-app-dark-box rounded-lg px-4 py-2"
					>
						<Text className="text-status-error text-sm font-medium">Cancel</Text>
					</Pressable>
				</View>
			)}
		</View>
	);
}

export default function JobsScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const { jobs, activeJobCount, isLoading, error, pause, resume, cancel } = useJobs();
	const [filter, setFilter] = useState<JobFilter>("active");

	const filteredJobs = sortJobs(filterJobs(jobs, filter));

	const FilterButton = ({ type, label }: { type: JobFilter; label: string }) => (
		<Pressable
			accessibilityRole="button"
			onPress={() => setFilter(type)}
			className={`px-4 py-2 rounded-full ${
				filter === type ? "bg-accent" : "bg-app-box"
			}`}
		>
			<Text
				className={`text-sm font-medium ${
					filter === type ? "text-accent-ink" : "text-ink-dull"
				}`}
			>
				{label}
			</Text>
		</Pressable>
	);

	return (
		<View className="flex-1 bg-app">
			{/* Header */}
			<View
				className="bg-app-box border-b border-app-line"
				style={{ paddingTop: Platform.OS === "ios" ? 18 : insets.top + 8 }}
			>
				<View className="px-4 pb-4 flex-row items-center gap-3">
					<View className="flex-1">
						<Text className="text-ink text-xl font-bold">Jobs</Text>
						<Text className="text-ink-dull text-sm mt-0.5">
							{activeJobCount > 0
								? `${activeJobCount} ${t(activeJobCount === 1 ? "active job" : "active jobs")}`
								: "No active jobs"}
						</Text>
					</View>
					<GlassButton
						onPress={() => router.back()}
						icon={<X size={20} color={colors.symbol.DEFAULT} weight="bold" />}
					/>
				</View>

				{/* Filter Tabs */}
				<View className="flex-row gap-2 px-4 pb-3">
					<FilterButton type="active" label="Active" />
					<FilterButton type="completed" label="History" />
					<FilterButton type="all" label="All" />
				</View>
			</View>

			{/* Content */}
			{isLoading ? (
				<View className="flex-1 items-center justify-center">
					<ActivityIndicator size="large" color={colors.link} />
				</View>
			) : error ? (
				<QueryError error={error instanceof Error ? error : new Error(t("Could not load jobs"))} />
			) : filteredJobs.length === 0 ? (
				<View className="flex-1 items-center justify-center p-8">
					<Text className="text-ink-dull text-sm text-center">
						{filter === "active"
							? "No active jobs"
							: filter === "completed"
							? "No completed jobs"
							: "No jobs"}
					</Text>
				</View>
			) : (
				<FlatList
					data={filteredJobs}
					keyExtractor={(item) => item.id}
					renderItem={({ item }) => (
						<JobCard
							job={item}
							onPause={pause}
							onResume={resume}
							onCancel={cancel}
						/>
					)}
					contentContainerStyle={{ padding: 16, paddingBottom: insets.bottom + 16 }}
				/>
			)}
		</View>
	);
}
