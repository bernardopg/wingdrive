import { LocalizedText as Text } from "../i18n/LocalizedText";
import React, {useState} from 'react';
import { View, FlatList, Pressable } from "react-native";
import {useJobs, type ExtendedJobListItem} from '../hooks/useJobs';
import { QueryError } from "./QueryError";
import { ProgressBar } from "./primitive";
import { useTranslation } from "react-i18next";

import { filterJobs, getJobDisplayName, getJobSubtext, getJobTarget, sortJobs } from "./jobLogic";

interface JobCardProps {
	job: ExtendedJobListItem;
	onPause: (jobId: string) => Promise<void>;
	onResume: (jobId: string) => Promise<void>;
	onCancel: (jobId: string) => Promise<void>;
}

function JobCard({job, onPause, onResume, onCancel}: JobCardProps) {
	const { t } = useTranslation("common");
	const isRunning = job.status === 'running';
	const isPaused = job.status === 'paused';
	const canControl = isRunning || isPaused;
	const target = getJobTarget(job);

	return (
		<View className="bg-app-box border border-app-line rounded-lg p-3 mb-2">
			<View className="flex-row items-start justify-between mb-2">
				<View className="flex-1 mr-2">
					<Text className="text-ink text-sm font-semibold" numberOfLines={1}>
						{getJobDisplayName(job)}
					</Text>
					{target && (
						<Text className="text-ink text-xs mt-0.5" numberOfLines={1}>
							{target}
						</Text>
					)}
					<Text className="text-ink-dull text-xs mt-0.5" numberOfLines={job.status === "failed" ? 4 : 1}>
						{getJobSubtext(job, "items")}
					</Text>
				</View>

				{canControl && (
					<View className="flex-row gap-2">
						{isRunning && (
							<Pressable
								accessibilityRole="button"
								onPress={() => onPause(job.id)}
								className="bg-app-dark-box rounded-md px-2 py-1"
							>
								<Text className="text-ink-dull text-xs font-medium">Pause</Text>
							</Pressable>
						)}
						{isPaused && (
							<Pressable
								accessibilityRole="button"
								onPress={() => onResume(job.id)}
								className="bg-app-dark-box rounded-md px-2 py-1"
							>
								<Text className="text-link text-xs font-medium">Resume</Text>
							</Pressable>
						)}
						<Pressable
							accessibilityRole="button"
							onPress={() => onCancel(job.id)}
							className="bg-app-dark-box rounded-md px-2 py-1"
						>
							<Text className="text-ink-dull text-xs font-medium">Cancel</Text>
						</Pressable>
					</View>
				)}
			</View>

			{/* Progress Bar */}
			{job.progress !== null && job.progress !== undefined && (
				<ProgressBar fraction={job.progress} label={t(getJobDisplayName(job))} />
			)}
		</View>
	);
}

export function JobManagerPanel() {
	const {jobs, activeJobCount, pause, resume, cancel, isLoading, error} =
		useJobs();
	const [showAll, setShowAll] = useState(false);

	const displayedJobs = sortJobs(showAll ? jobs : filterJobs(jobs, "active"));

	if (isLoading) {
		return (
			<View className="bg-app-box border border-app-line rounded-xl overflow-hidden mb-6">
				<View className="px-6 py-4 border-b border-app-line">
					<Text className="text-base font-semibold text-ink">Jobs</Text>
					<Text className="text-ink-dull text-sm mt-1">Loading jobs...</Text>
				</View>
			</View>
		);
	}

	if (jobs.length === 0 && !error) {
		return null;
	}

	return (
		<View className="bg-app-box border border-app-line rounded-xl overflow-hidden mb-6">
			{/* Header */}
			<View className="px-6 py-4 border-b border-app-line flex-row items-center justify-between">
				<View className="flex-row items-center gap-2">
					<Text className="text-base font-semibold text-ink">Jobs</Text>
					{activeJobCount > 0 && (
						<View className="bg-accent rounded-full px-2 py-0.5 min-w-[20px] items-center">
							<Text className="text-accent-ink text-[10px] font-bold">
								{activeJobCount}
							</Text>
						</View>
					)}
				</View>

				{jobs.length > activeJobCount && (
					<Pressable accessibilityRole="button" onPress={() => setShowAll(!showAll)}>
						<Text className="text-link text-xs font-medium">
							{showAll ? 'Active Only' : 'Show All'}
						</Text>
					</Pressable>
				)}
			</View>

			{/* Job List */}
			<View className="px-3 py-3">
				{error && <QueryError error={error} />}
				{displayedJobs.length === 0 && !error && (
					<Text className="text-ink-faint text-center text-sm py-6">
						No active jobs
					</Text>
				)}
				{displayedJobs.length > 0 && (
					<FlatList
						data={displayedJobs}
						keyExtractor={(item) => item.id}
						renderItem={({item}) => (
							<JobCard
								job={item}
								onPause={pause}
								onResume={resume}
								onCancel={cancel}
							/>
						)}
						scrollEnabled={false}
					/>
				)}
			</View>
		</View>
	);
}
